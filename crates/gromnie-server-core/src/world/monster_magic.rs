//! How monsters cast spells: a bolt of War Magic now and then instead of a swing.
//!
//! They turn to their target and hold out their arms, the bolt leaves a moment later, and they stand again.
//! `flights` has the rest. `foes` and `chases` decide whom they fight.
//!
//! TODO: Mana. In ACE, a monster that doesn't have enough anymore stops casting.
//!
//! TODO: Retail aimed ahead of players who moved.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::State;
use super::casting::Spells;
use super::examine::roll;
use super::fights::{Fight, MAX_WAITING};
use super::flights::{Load, Throw};
use super::foes::Stage;
use super::monsters::Living;
use crate::bolts::Bolt;
use crate::monsters::{KnownSpellRecord, Monster};
use crate::movement::Forward;
use crate::spells::SpellRecord;
use crate::store::{Store, StoreError};

/// A spell that a monster can cast.
#[derive(Debug)]
pub(super) struct KnownSpell {
    known: KnownSpellRecord,
    spell: SpellRecord,
    bolt: &'static Bolt,
}

/// How a monster attacks next.
#[derive(Clone, Debug)]
pub(super) enum Plan {
    Swing,
    /// It has a bow.
    Shoot,
    Cast(Arc<KnownSpell>),
}

impl Spells {
    /// The spells that this monster knows. `None` if there's one that it can't cast.
    pub(super) async fn known_by(
        &self,
        store: &dyn Store,
        monster: &Monster,
    ) -> Result<Option<Vec<Arc<KnownSpell>>>, StoreError> {
        if monster.spells.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let all = self.all(store).await?;
        let all: BTreeMap<u16, &SpellRecord> = all.iter().map(|spell| (spell.id, spell)).collect();
        let spells = monster.spells.iter().map(|known| {
            let spell = *all.get(&known.spell)?;
            Some(Arc::new(KnownSpell {
                known: known.clone(),
                spell: spell.clone(),
                bolt: spell.bolt()?,
            }))
        });
        Ok(spells.collect())
    }
}

impl Living {
    /// How it attacks next. It sticks to that until it did, however long it has to run
    /// first, as in ACE. The chances are tried one after the other, as in its `TryRollSpell`.
    pub(super) fn plan(&mut self) -> Plan {
        let spells = &self.spells;
        let usual = if self.archer.is_some() {
            Plan::Shoot
        } else {
            Plan::Swing
        };
        let plan = self.plan.get_or_insert_with(|| {
            let mut spells = spells.iter();
            let spell = spells.find(|it| roll() < f64::from(it.known.chance));
            spell.map_or(usual, |spell| Plan::Cast(spell.clone()))
        });
        plan.clone()
    }
}

impl State {
    /// Whether the player is close enough for this spell of the monster.
    pub(super) fn is_in_range(&self, id: u32, target: u32, spell: &KnownSpell) -> bool {
        let monster = self.monsters.living(id);
        let session = self.sessions.get(&target);
        monster.zip(session).is_some_and(|(monster, session)| {
            let range = spell.spell.reach(monster.war_magic);
            let there = session.body.position();
            monster.position.is_in_range(there, range)
        })
    }

    /// Begin to cast a spell at a player.
    pub(super) fn cast_at(&mut self, id: u32, target: u32, spell: Arc<KnownSpell>, at: f64) {
        let there = self.sessions.get(&target).map(|it| *it.body.position());
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        if let Some(there) = there {
            let place = &mut Arc::make_mut(&mut living.monster).position;
            *place = place.facing(&there);
        }
        let mut state = living.moves(true);
        state.motion.forward = Some(Forward::Cast);
        living.stage = Some(Stage::Casting {
            target,
            lands: Some(at + f64::from(spell.known.lands)),
            ends: at + f64::from(spell.known.lasts),
            spell,
        });
        let here = living.monster.position;
        self.show_fight(&here, None, &Fight::Casts { monster: id, state });
    }

    /// The bolt leaves, and the monster stands again. Nothing leaves if the player died
    /// or left.
    pub(super) fn throw_at(&mut self, id: u32, target: u32, spell: &KnownSpell, now: f64) {
        let Some(monster) = self.monsters.living(id) else {
            return;
        };
        let (here, skill, name) = (monster.position, monster.war_magic, monster.name.clone());
        if self.may_attack(id, target).is_err() {
            // There's nobody to throw it at.
        } else if self.is_in_range(id, target, spell) {
            let throw = Throw {
                by: id,
                target,
                spell: spell.spell.clone(),
                bolt: spell.bolt,
                skill,
            };
            self.launch(now, &here, Load::Bolt(throw));
        } else if let Some(session) = self.sessions.get_mut(&target)
            && session.fights.len() < MAX_WAITING
        {
            let text = format!("{name} tried to cast a spell on you, but was too far away!");
            session.tell_own(Fight::Magic(text));
        }
        if let Some(living) = self.monsters.get_mut(id) {
            let state = living.moves(true);
            self.show_fight(&here, None, &Fight::Roused { monster: id, state });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_1_SQRT_2;

    use asheron_rs::enums::DamageType;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::{MonsterRecord, temporary};
    use crate::movement::Position;
    use crate::store::{MemoryStore, Played};
    use crate::world::player_deaths::Blow;
    use crate::world::{Presence, Sighting, World};

    /// A world with a golem that stands so many meters from where players enter.
    async fn world(away: f32, change: impl Fn(&mut MonsterRecord)) -> Arc<World> {
        let [_, _, mut golem, ..] = temporary();
        golem.idles.clear();
        golem.cell = Position::HOLTBURG.cell;
        golem.x = Position::HOLTBURG.origin[0] + away;
        golem.y = Position::HOLTBURG.origin[1];
        golem.z = Position::HOLTBURG.origin[2];
        golem.war_magic = 1000;
        change(&mut golem);
        let store = MemoryStore::new().with_monsters(vec![golem]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        world
    }

    /// With a lot of health.
    fn play(world: &Arc<World>) -> Presence {
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 100_000;
        stats.vitals[0].current = 100_000;
        let fellow = Fellow::new(1, "Ari", &stats);
        let setup = CharacterSetup::default();
        let mut player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
        player.finish_loading(0.0);
        player.look(0.0);
        player
    }

    /// What the player sees until then, with a look every tenth of a second.
    fn pass(world: &World, player: &mut Presence, from: f64, to: f64) -> Vec<Fight> {
        let mut seen = Vec::new();
        for step in 1..=((to - from) * 10.0).round() as u32 {
            let now = from + f64::from(step) / 10.0;
            world.expire(now);
            seen.extend(player.look(now).into_iter().filter_map(|it| match it {
                Sighting::Fight(fight) => Some(fight),
                _ => None,
            }));
        }
        seen
    }

    fn count(fights: &[Fight], is_one: fn(&Fight) -> bool) -> usize {
        fights.iter().filter(|it| is_one(it)).count()
    }

    fn is_cast(fight: &Fight) -> bool {
        matches!(fight, Fight::Casts { .. })
    }

    fn is_swing(fight: &Fight) -> bool {
        matches!(fight, Fight::MonsterSwing(_))
    }

    fn golem_id() -> u32 {
        temporary()[2].id
    }

    #[tokio::test]
    async fn a_golem_casts_as_often_as_in_ace() {
        let world = world(1.0, |golem| golem.attacks.truncate(1)).await;
        let mut player = play(&world);
        let seen = pass(&world, &mut player, 0.0, 10_000.0);
        let (casts, swings) = (count(&seen, is_cast), count(&seen, is_swing));
        let share = casts as f64 / (casts + swings) as f64;
        // 6% for each of two spells
        assert!((0.09..0.14).contains(&share), "{casts} and {swings}");
        // The last one may not have left yet.
        let casting = world.lock().monsters.get(golem_id()).unwrap().stage.clone();
        let is_open = matches!(casting, Some(Stage::Casting { lands: Some(_), .. }));
        let launched = count(&seen, |it| matches!(it, Fight::Launched(_)));
        assert_eq!(launched + usize::from(is_open), casts);
    }

    /// Otherwise, one that has to run far would nearly always cast in the end.
    #[tokio::test]
    async fn a_golem_that_runs_has_decided_how_it_attacks() {
        let world = world(10.0, |golem| {
            golem.spells.truncate(1);
            golem.spells[0].chance = 0.0;
        })
        .await;
        let mut player = play(&world);
        pass(&world, &mut player, 0.0, 2.0);
        let mut state = world.lock();
        let living = state.monsters.get_mut(golem_id()).unwrap();
        assert!(matches!(living.stage, Some(Stage::Walking(_))));
        let spell = living.spells[0].clone();
        living.spells = vec![Arc::new(KnownSpell {
            known: KnownSpellRecord {
                chance: 1.0,
                ..spell.known.clone()
            },
            spell: spell.spell.clone(),
            bolt: spell.bolt,
        })];
        drop(state);
        let seen = pass(&world, &mut player, 2.0, 12.0);
        let first = seen.iter().find(|it| is_cast(it) || is_swing(it));
        assert!(first.is_some_and(is_swing), "{seen:?}");
        assert!(count(&seen, is_cast) > 0);
    }

    /// The player dies of something else.
    fn kill(world: &World, now: f64) {
        let blow = Blow {
            by: golem_id(),
            name: "Mud Golem",
            kind: DamageType::BLUDGEONING,
            is_critical: false,
        };
        world.lock().hurt_player(now, 1, u32::MAX, &blow);
    }

    fn is_turn(fight: &Fight) -> bool {
        matches!(fight, Fight::Turn { .. })
    }

    /// How long the golem turned before it cast. It has to turn halfway around.
    fn time_to_turn(world: &World, player: &mut Presence, from: f64) -> f64 {
        let mut now = from;
        let mut next = |is_one: fn(&Fight) -> bool| {
            loop {
                let seen = pass(world, player, now, now + 0.1);
                now += 0.1;
                assert!(now < from + 20.0);
                if count(&seen, is_one) > 0 {
                    return now;
                }
            }
        };
        let begins = next(is_turn);
        next(is_cast) - begins
    }

    /// In the captures, golems that had run in the same fight turned 1.2 to 1.5 times as fast.
    #[tokio::test]
    async fn a_golem_that_has_run_turns_faster() {
        for (has_run, seconds) in [(false, 1.047), (true, 0.698)] {
            let world = world(10.0, |golem| {
                golem.spells[0].chance = 1.0;
                // East, away from the player
                (golem.qw, golem.qz) = (FRAC_1_SQRT_2, -FRAC_1_SQRT_2);
            })
            .await;
            let mut player = play(&world);
            pass(&world, &mut player, 0.0, 0.1);
            world.lock().monsters.get_mut(golem_id()).unwrap().has_run = has_run;
            let took = time_to_turn(&world, &mut player, 0.1);
            assert!((took - seconds).abs() < 0.11, "{took}");
        }
    }

    #[tokio::test]
    async fn a_golem_only_turns_faster_until_it_is_calm() {
        let world = world(10.0, |golem| golem.spells.clear()).await;
        let mut player = play(&world);
        pass(&world, &mut player, 0.0, 5.0);
        assert!(world.lock().monsters.get(golem_id()).unwrap().has_run);
        // It goes home, and the player comes back to life later.
        kill(&world, 5.0);
        let calms_down = (0..300).any(|step| {
            let now = 5.0 + f64::from(step) / 10.0;
            pass(&world, &mut player, now, now + 0.1);
            let state = world.lock();
            let golem = state.monsters.get(golem_id()).unwrap();
            assert!(golem.is_roused || !golem.has_run);
            !golem.is_roused
        });
        assert!(calms_down);
    }

    #[tokio::test]
    async fn a_golem_that_comes_back_to_life_has_not_run() {
        let world = world(10.0, |golem| golem.spells.clear()).await;
        let mut player = play(&world);
        pass(&world, &mut player, 0.0, 5.0);
        let mut state = world.lock();
        assert!(state.monsters.get(golem_id()).unwrap().has_run);
        state.hurt_monster(5.0, 1, golem_id(), 1000);
        let golem = state.monsters.get_mut(golem_id()).unwrap();
        golem.revive();
        assert!(golem.is_alive() && !golem.has_run);
    }

    #[tokio::test]
    async fn a_golem_does_not_cast_at_someone_who_died_while_it_turned() {
        let world = world(10.0, |golem| {
            golem.spells[0].chance = 1.0;
            (golem.qw, golem.qz) = (FRAC_1_SQRT_2, -FRAC_1_SQRT_2);
        })
        .await;
        let mut player = play(&world);
        let mut now = 0.0;
        while count(&pass(&world, &mut player, now, now + 0.1), is_turn) == 0 {
            now += 0.1;
            assert!(now < 10.0);
        }
        kill(&world, now + 0.1);
        let seen = pass(&world, &mut player, now + 0.1, now + 10.0);
        assert_eq!(count(&seen, is_cast), 0, "{seen:?}");
    }

    #[tokio::test]
    async fn a_golem_that_dies_finishes_nothing() {
        // While it casts, and while the bolt flies
        for is_flying in [false, true] {
            let world = world(10.0, |golem| golem.spells[0].chance = 1.0).await;
            let mut player = play(&world);
            let is_time = |seen: &[Fight]| match is_flying {
                false => count(seen, is_cast) > 0,
                true => count(seen, |it| matches!(it, Fight::Launched(_))) > 0,
            };
            let mut now = 0.0;
            while !is_time(&pass(&world, &mut player, now, now + 0.1)) {
                now += 0.1;
                assert!(now < 10.0);
            }
            now += 0.1;
            // The connection of the target waits for the bolt, as the golem has none.
            assert_eq!(player.next_hit(now).is_some(), is_flying);
            world.lock().hurt_monster(now, 1, golem_id(), 1000);
            let seen = pass(&world, &mut player, now, now + 10.0);
            assert_eq!(count(&seen, |it| matches!(it, Fight::Launched(_))), 0);
            let is_text = |it: &Fight| matches!(it, Fight::Magic(_));
            assert_eq!(count(&seen, is_text), 0, "{seen:?}");
        }
    }

    #[tokio::test]
    async fn monsters_with_spells_that_they_cannot_cast_are_left_out() {
        // Heal Self I, and one that isn't there
        for spell in [6, 9999] {
            let [_, _, mut golem, ..] = temporary();
            golem.idles.clear();
            golem.spells[0].spell = spell;
            let store = MemoryStore::new().with_monsters(vec![golem]);
            let world = World::new();
            world.load_npcs(&store).await.unwrap();
            let problems = world.load_monsters(&store).await.unwrap();
            assert_eq!(problems, ["UNUSABLE_MONSTER 0x7EDEE102"]);
        }
    }
}
