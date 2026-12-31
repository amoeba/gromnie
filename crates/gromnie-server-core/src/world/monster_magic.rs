//! How monsters cast spells: now and then instead of a swing or a shot, they throw a bolt of War
//! Magic or drain stamina.
//!
//! They turn to their target and hold out their arms, the spell works a moment later, and they
//! stand again. `flights` has the rest about bolts. `foes` and `chases` decide whom they fight.
//!
//! Each spell takes as much of their mana as it takes from a player's. As in ACE, a monster that
//! doesn't have enough for one attacks in another way. No capture shows one that ran out: they
//! never missed more than 16 of 100.
//!
//! TODO: Retail aimed ahead of players who moved.

use std::collections::BTreeMap;
use std::sync::Arc;

use asheron_rs::enums::Sound;

use super::State;
use super::casting::{LOST_HEALTH, Spells, count, effect};
use super::examine::roll;
use super::fights::{Fight, MAX_WAITING};
use super::flights::{Load, Throw};
use super::foes::Stage;
use super::healing::STAMINA;
use super::monsters::Living;
use crate::bolts::Bolt;
use crate::combat::USUAL_BLOW;
use crate::monsters::{KnownSpellRecord, Monster};
use crate::movement::Forward;
use crate::spells::SpellRecord;
use crate::store::{Store, StoreError};

/// A spell that a monster can cast.
#[derive(Debug)]
pub(super) struct KnownSpell {
    known: KnownSpellRecord,
    spell: SpellRecord,
    /// Without one, it drains stamina.
    bolt: Option<&'static Bolt>,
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
            let bolt = spell.bolt();
            // Whoever throws a curse at a player has to store it, and monsters can't.
            if bolt.is_none() && !spell.drains_stamina() || spell.change().is_curse() {
                return None;
            }
            Some(Arc::new(KnownSpell {
                known: known.clone(),
                spell: spell.clone(),
                bolt,
            }))
        });
        Ok(spells.collect())
    }
}

impl Living {
    /// How it attacks next. It sticks to that until it did, however long it has to run
    /// first, as in ACE. The chances are tried one after the other, as in its `TryRollSpell`.
    pub(super) fn plan(&mut self) -> Plan {
        let (spells, mana) = (&self.spells, self.mana);
        let usual = if self.archer.is_some() {
            Plan::Shoot
        } else {
            Plan::Swing
        };
        let plan = self.plan.get_or_insert_with(|| {
            let mut spells = spells.iter().filter(|it| it.spell.mana <= mana);
            let spell = spells.find(|it| roll() < f64::from(it.known.chance));
            spell.map_or(usual, |spell| Plan::Cast(spell.clone()))
        });
        plan.clone()
    }
}

impl State {
    /// Whether the target is close enough for this spell of the monster.
    pub(super) fn is_in_range(&self, id: u32, target: u32, spell: &KnownSpell) -> bool {
        let monster = self.monsters.living(id);
        let there = self.place_of(target);
        monster.zip(there).is_some_and(|(monster, there)| {
            let range = spell.spell.reach(monster.war_magic);
            monster.position.is_in_range(&there, range)
        })
    }

    /// Begin to cast a spell at a target.
    pub(super) fn cast_at(&mut self, id: u32, target: u32, spell: Arc<KnownSpell>, at: f64) {
        let there = self.place_of(target);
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

    /// The spell works, and the monster stands again. Nothing happens if the target died or
    /// left.
    pub(super) fn throw_at(&mut self, id: u32, target: u32, spell: &KnownSpell, now: f64) {
        if let Some(living) = self.monsters.get_mut(id) {
            living.mana = living.mana.saturating_sub(spell.spell.mana);
        }
        let Some(monster) = self.monsters.living(id) else {
            return;
        };
        let (here, skill, name) = (monster.position, monster.war_magic, monster.name.clone());
        if self.may_attack(id, target).is_err() {
            // There's nobody to throw it at.
        } else if self.is_in_range(id, target, spell) {
            if let Some(bolt) = spell.bolt {
                let throw = Throw {
                    by: id,
                    target,
                    spell: spell.spell.clone(),
                    bolt,
                    skill,
                    boost: 1.0,
                    blow: USUAL_BLOW,
                };
                self.launch(now, &here, Load::Bolt(throw));
            } else {
                self.drain(now, id, target, &spell.spell);
            }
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

    /// The monster takes stamina from a target, but only as much as it can use. Players also
    /// see and read about it if that's nothing, as in the captures.
    fn drain(&mut self, now: f64, id: u32, target: u32, spell: &SpellRecord) {
        let monster = self.monsters.living(id);
        let monster = monster.map(|it| (it.name.clone(), it.war_magic));
        // Nothing resists this but Magic Defense, so the kind of damage doesn't matter.
        let hit = self.target(now, target, LOST_HEALTH);
        let Some(((name, skill), hit)) = monster.zip(hit) else {
            return;
        };
        if self.is_shielded(target) {
            return;
        }
        if self.resists(&name, target, skill, hit.magic_defense) {
            let sound = Sound::ResistSpell;
            self.show_fight(&hit.place, None, &Fight::Sound { by: target, sound });
            return;
        }
        // What someone who logs off has is stored already.
        let session = self.sessions.get(&target);
        let session = session.filter(|it| it.leaves_at.is_none());
        let points = session.map(|it| it.details.traits.vitals[STAMINA]);
        let points = points.or_else(|| self.monsters.get(target).map(|it| it.stamina));
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let missing = living.monster.max_stamina.saturating_sub(living.stamina);
        let [lost, gained] = spell.moved(points.unwrap_or(0), missing);
        living.stamina += gained;
        self.tire(now, target, lost);
        if let Some(living) = self.monsters.get_mut(target) {
            living.tire(lost);
        }
        let seen = effect(target, spell.script as i32, spell.intensity());
        self.show_fight(&hit.place, None, &seen);
        // Also the two spaces are from the captures.
        let lost = match lost {
            0 => "fail to affect your  stamina".into(),
            _ => format!("lose {} of stamina", count(lost)),
        };
        let spell = &spell.name;
        self.tell_target(
            target,
            format!("You {lost} due to {name} casting {spell} on you"),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_1_SQRT_2;

    use asheron_rs::enums::{AttackHeight, DamageType};

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::combat::Damage;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::{MonsterRecord, temporary};
    use crate::movement::Position;
    use crate::store::{MemoryStore, Played};
    use crate::world::fights::Attempt;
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
        let world = world(1.0, |golem| {
            golem.attacks.truncate(1);
            golem.spells.truncate(3);
            golem.mana = 1_000_000;
        })
        .await;
        let mut player = play(&world);
        let seen = pass(&world, &mut player, 0.0, 10_000.0);
        let (casts, swings) = (count(&seen, is_cast), count(&seen, is_swing));
        let share = casts as f64 / (casts + swings) as f64;
        // 6% for each of two spells, and 2% for the third
        assert!((0.11..0.16).contains(&share), "{casts} and {swings}");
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

    /// What the golem has of this.
    fn has(world: &World, vital: fn(&Living) -> u32) -> u32 {
        vital(world.lock().monsters.get(golem_id()).unwrap())
    }

    #[tokio::test]
    async fn each_spell_costs_a_golem_mana_that_comes_back() {
        let world = world(10.0, |golem| {
            golem.spells.retain(|it| it.spell == 65);
            golem.spells[0].chance = 1.0;
        })
        .await;
        let mut player = play(&world);
        let mut now = 0.0;
        while count(&pass(&world, &mut player, now, now + 0.1), is_cast) == 0 {
            now += 0.1;
        }
        // It costs nothing yet, as in the captures.
        assert_eq!(has(&world, |it| it.mana), 100);
        pass(&world, &mut player, now + 0.1, now + 0.7);
        assert_eq!(has(&world, |it| it.mana), 90);
        kill(&world, now + 0.7);
        pass(&world, &mut player, now + 0.7, now + 21.0);
        assert_eq!(has(&world, |it| it.mana), 94);
    }

    #[tokio::test]
    async fn a_golem_loses_stamina_when_it_swings_and_when_someone_attacks_it() {
        let world = world(1.0, |golem| golem.spells.clear()).await;
        let mut player = play(&world);
        let mut now = 0.0;
        while count(&pass(&world, &mut player, now, now + 0.1), is_swing) == 0 {
            now += 0.1;
        }
        assert_eq!(has(&world, |it| it.stamina), 120);
        let mut state = world.lock();
        // It doesn't matter whether this hits.
        let attempt = Attempt {
            by: 1,
            target: golem_id(),
            height: AttackHeight::Medium,
            skill: 0,
            is_missile: false,
            weapon: Damage {
                most: 1.0,
                variance: 0.0,
            },
            is_armed: true,
            kind: DamageType::BLUDGEONING,
            power: 0.5,
            attribute: 1.0,
            blow: USUAL_BLOW,
            from: Position::HOLTBURG,
        };
        state.try_to_hit(now, attempt);
        drop(state);
        assert_eq!(has(&world, |it| it.stamina), 119);
    }

    /// Once, a player read in the captures that they had lost 3 points of stamina.
    #[tokio::test]
    async fn a_golem_drains_as_much_stamina_as_it_can_use() {
        let mut spells = crate::spells::temporary().into_iter();
        let drain = spells.find(|it| it.id == 1249).unwrap();
        // What the golem misses, what the player has and loses, and what the golem gets
        for (missing, points, lost, gained) in [
            (0, 200, 0, 0),
            (6, 200, 3, 6),
            (100, 200, 20, 40),
            (121, 1000, 30, 60),
        ] {
            let world = world(5.0, |_| {}).await;
            let mut player = play(&world);
            let mut state = world.lock();
            state.monsters.get_mut(golem_id()).unwrap().stamina -= missing;
            let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
            traits.vitals[STAMINA] = points;
            state.drain(0.1, golem_id(), 1, &drain);
            let left = state.sessions[&1].details.traits.vitals[STAMINA];
            assert_eq!(points - left, lost, "with {missing}");
            drop(state);
            assert_eq!(has(&world, |it| it.stamina), 121 - missing + gained);
            let told = player.look(0.1).into_iter().find_map(|it| match it {
                Sighting::Fight(Fight::Magic(text)) => Some(text),
                _ => None,
            });
            let lost = match lost {
                0 => "fail to affect your  stamina".into(),
                _ => format!("lose {lost} points of stamina"),
            };
            let text = format!("You {lost} due to Mud Golem casting Drain Stamina Other I on you");
            assert_eq!(told, Some(text));
        }
    }

    /// A golem, and a drudge this far away from it.
    async fn golem_and_drudge(away: f32) -> (Arc<World>, u32) {
        let [mut drudge, _, mut golem, ..] = temporary();
        let id = drudge.id;
        let start = Position::HOLTBURG;
        for (monster, east) in [(&mut golem, 0.0), (&mut drudge, away)] {
            monster.idles.clear();
            monster.cell = start.cell;
            [monster.x, monster.y, monster.z] = start.origin;
            monster.x += east;
        }
        golem.war_magic = 1000;
        let store = MemoryStore::new().with_monsters(vec![golem, drudge]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        assert!(world.load_monsters(&store).await.unwrap().is_empty());
        (world, id)
    }

    #[tokio::test]
    async fn a_golem_can_cast_at_a_creature() {
        for (away, is_in_range) in [(10.0, true), (100.0, false)] {
            let (world, drudge) = golem_and_drudge(away).await;
            let mut state = world.lock();
            let living = state.monsters.get_mut(golem_id()).unwrap();
            let spell = living.spells[0].clone();
            assert_eq!(state.is_in_range(golem_id(), drudge, &spell), is_in_range);
            // It turns first.
            let living = state.monsters.get_mut(golem_id()).unwrap();
            living.plan = Some(Plan::Cast(spell.clone()));
            let here = living.monster.position.heading_to(270.0);
            Arc::make_mut(&mut living.monster).position = here;
            state.attack(golem_id(), drudge, 0.0);
            let stage = |state: &State| state.monsters.get(golem_id()).unwrap().stage.clone();
            let turning = stage(&state);
            assert!(matches!(turning, Some(Stage::Turning { target, .. }) if target == drudge));
            state.cast_at(golem_id(), drudge, spell, 1.0);
            let casting = stage(&state);
            assert!(matches!(casting, Some(Stage::Casting { target, .. }) if target == drudge));
            let there = state.monsters.place(drudge).unwrap();
            let here = state.monsters.place(golem_id()).unwrap();
            assert!(here.angle_to(&there) < 0.001);
        }
    }

    #[tokio::test]
    async fn a_golem_drains_stamina_from_a_creature() {
        let mut spells = crate::spells::temporary().into_iter();
        let drain = spells.find(|it| it.id == 1249).unwrap();
        let (world, drudge) = golem_and_drudge(5.0).await;
        let mut state = world.lock();
        state.monsters.get_mut(golem_id()).unwrap().stamina = 0;
        state.monsters.get_mut(drudge).unwrap().stamina = 200;
        state.drain(0.1, golem_id(), drudge, &drain);
        // As from a player with as much
        let stamina = |id: u32| state.monsters.get(id).unwrap().stamina;
        assert_eq!([stamina(golem_id()), stamina(drudge)], [40, 180]);
    }

    /// What they have is stored already.
    #[tokio::test]
    async fn a_golem_drains_nothing_from_someone_who_logs_off() {
        let mut spells = crate::spells::temporary().into_iter();
        let drain = spells.find(|it| it.id == 1249).unwrap();
        let world = world(5.0, |_| {}).await;
        let _player = play(&world);
        let mut state = world.lock();
        state.monsters.get_mut(golem_id()).unwrap().stamina -= 100;
        let session = state.sessions.get_mut(&1).unwrap();
        session.leaves_at = Some(10.0);
        session.details.traits.vitals[STAMINA] = 200;
        state.drain(0.1, golem_id(), 1, &drain);
        assert_eq!(state.sessions[&1].details.traits.vitals[STAMINA], 200);
        drop(state);
        assert_eq!(has(&world, |it| it.stamina), 21);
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
        // Heal Self I, Corrosion I, and one that isn't there
        for spell in [6, 5387, 9999] {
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
