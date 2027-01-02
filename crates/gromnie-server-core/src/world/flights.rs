//! Bolts and arrows on their way. What they do is decided when they arrive.
//!
//! The connection of whoever threw them wakes up for that, or of the target if it was a
//! monster. For a pet, that's its owner's. `World::expire` does the rest.

use std::sync::Arc;

use asheron_rs::enums::{AttackHeight, DamageType, Sound};

use super::examine::roll;
use super::fights::{Fight, MAX_WAITING, is_due};
use super::player_deaths::Blow;
use super::shots::Shot;
use super::{Presence, State};
use crate::bolts::{Bolt, Build, HUMAN, Path, Spread, path};
use crate::cloaks::Harm;
use crate::combat::{NETHER, splatter};
use crate::enchantments::Standing;
use crate::items::{Definition, LAST_ITEM_ID};
use crate::movement::Position;
use crate::spells::SpellRecord;

/// How often a spell of war magic does more damage: ACE's `defaultMagicCritFrequency`.
const CRITICAL_CHANCE: f64 = 0.05;
/// How long clients know a bolt after it hit, in seconds. It took 4.97 to 5.05 in the
/// captures.
const BURNT_OUT: f64 = 5.0;
/// The IDs of bolts come after those of items. They're used again when all were.
const FIRST_ID: u32 = LAST_ITEM_ID + 1;
const IDS: u32 = FIRST_HELD_ID - FIRST_ID;
/// Then come those of what monsters hold.
pub(super) const FIRST_HELD_ID: u32 = 0xFF00_0000;

/// The target of a bolt that won't hit anyone.
const NOBODY: u32 = 0;

/// Something that flies.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Missile {
    /// A bolt, whose effects are this strong.
    Bolt {
        bolt: &'static Bolt,
        intensity: f32,
    },
    Arrow(Arc<Definition>),
}

/// The same, as clients are told about it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Flying {
    pub(crate) id: u32,
    pub(crate) missile: Missile,
    pub(crate) path: Path,
}

/// A curse that a player threw, and that hit. Their connection tells them about it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandedCurse {
    pub(crate) spell: SpellRecord,
    pub(crate) target: u32,
    /// The name of the target
    pub(crate) name: String,
    /// How it gets along with others on a monster. `None` for players: it works on them once
    /// `connection::enchantments` has stored it.
    pub(crate) standing: Option<Standing>,
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    /// It arrives then.
    Flies(f64),
    /// It hit something, and is gone then.
    Burst(f64),
}

/// A player or a monster who throws a bolt, and what they need for that.
#[derive(Clone, Debug)]
pub(super) struct Throw {
    pub(super) by: u32,
    pub(super) target: u32,
    pub(super) spell: SpellRecord,
    pub(super) bolt: &'static Bolt,
    /// How good they are in the spell's school.
    pub(super) skill: u32,
    /// What their wand multiplies the damage by: see `against_players`.
    pub(super) boost: f32,
    /// What a critical hit adds with their wand: `Stack::blow`.
    pub(super) blow: f32,
}

/// What a wand multiplies the damage to players by: it only adds half as much. Retail's last
/// client says so when someone examines a wand (`sub_5CA000` in its decompiled code), and it's
/// the same in ACE (`GetCasterElementalDamageModifier` in `WorldObject_Weapon.cs`).
fn against_players(boost: f32) -> f32 {
    1.0 + (boost - 1.0) / 2.0
}

/// What's left of a bolt of this kind from one player to another, before the target's own
/// resistance. For nether, that's ACE's `void_pvp_modifier`, which `SpellProjectile.cs` says
/// brings it closer to retail. The captures don't show it.
fn between_players(kind: DamageType) -> f32 {
    if kind == NETHER { 0.5 } else { 1.0 }
}

/// What someone sends on its way.
#[derive(Debug)]
pub(super) enum Load {
    Bolt(Throw),
    Arrow(Shot),
}

impl Load {
    fn by(&self) -> u32 {
        match self {
            Self::Bolt(throw) => throw.by,
            Self::Arrow(shot) => shot.by,
        }
    }

    fn target(&self) -> u32 {
        match self {
            Self::Bolt(throw) => throw.target,
            Self::Arrow(shot) => shot.target,
        }
    }

    fn kind(&self) -> DamageType {
        match self {
            Self::Bolt(throw) => throw.bolt.kind,
            Self::Arrow(shot) => shot.kind,
        }
    }

    fn missile(&self) -> Missile {
        match self {
            Self::Bolt(throw) => Missile::Bolt {
                bolt: throw.bolt,
                intensity: throw.spell.intensity(),
            },
            Self::Arrow(shot) => Missile::Arrow(shot.arrow.clone()),
        }
    }
}

#[derive(Debug)]
struct Flight {
    id: u32,
    load: Load,
    from: Position,
    stage: Stage,
    /// Whose clients know it.
    watchers: Vec<u32>,
}

#[derive(Debug, Default)]
pub(super) struct Flights {
    all: Vec<Flight>,
    /// How many there were.
    count: u32,
}

#[cfg(test)]
impl Flights {
    /// The arrows on their way.
    pub(super) fn arrows(&self) -> impl Iterator<Item = &Shot> {
        self.all.iter().filter_map(|it| match &it.load {
            Load::Arrow(shot) => Some(shot),
            _ => None,
        })
    }
}

impl State {
    /// Send something to a player or a living monster, and show that to everyone near,
    /// apart from whoever does it. That's several bolts for some spells. The first flies to the
    /// target, and the others hit whoever is in their way now, if anyone is. Nothing if the target
    /// isn't there.
    pub(super) fn launch(&mut self, now: f64, here: &Position, load: Load) -> Vec<Flying> {
        let by = load.by();
        let Some(target) = self.target(now, load.target(), load.kind()) else {
            return Vec::new();
        };
        let (build, there, height) = (self.build_of(by), &target.place, target.height);
        let ways = match &load {
            Load::Bolt(Throw { bolt, spell, .. }) => {
                let spread = Spread {
                    count: spell.bolts,
                    degrees: spell.spread,
                };
                bolt.volley(spread, here, build, there, height)
            }
            Load::Arrow(shot) => vec![path(here, build, there, height, shot.ballistics)],
        };
        let mut ways = ways.into_iter();
        let first = ways.next();
        let mut others = Vec::new();
        if let Load::Bolt(throw) = &load {
            for mut path in ways {
                let met = self.first_met(by, &path, throw.bolt);
                let target = met.map_or(NOBODY, |(id, _)| id);
                path.lasts = met.map_or(path.lasts, |(_, time)| time);
                let throw = Throw {
                    target,
                    ..throw.clone()
                };
                others.push((path, Load::Bolt(throw)));
            }
        }
        let first = first.map(|path| (path, load));
        let all = first.into_iter().chain(others);
        all.map(|(path, load)| self.let_fly(now, here, path, load))
            .collect()
    }

    /// Whom a bolt meets first of those that `by` can harm, and after how many seconds. It flies
    /// through everyone else.
    fn first_met(&self, by: u32, path: &Path, bolt: &Bolt) -> Option<(u32, f64)> {
        let (gravity, size) = (bolt.flight.gravity, bolt.size());
        let players = self.sessions.iter();
        let players = players.map(|(id, it)| (*id, *it.body.position(), HUMAN));
        let monsters = self.monsters.all().map(|it| &it.monster);
        let monsters = monsters.map(|it| (it.id, it.position, Build::of(it)));
        let met = players.chain(monsters).filter_map(|(id, there, build)| {
            let is_near = path.start.can_see(&there, true);
            let time = path
                .meets(&there, build, gravity, size)
                .filter(|_| is_near)?;
            self.may_attack(by, id).ok()?;
            Some((id, time))
        });
        met.min_by(|one, other| one.1.total_cmp(&other.1).then(one.0.cmp(&other.0)))
    }

    fn let_fly(&mut self, now: f64, here: &Position, path: Path, load: Load) -> Flying {
        let by = load.by();
        let flying = Flying {
            id: FIRST_ID + self.flights.count % IDS,
            missile: load.missile(),
            path,
        };
        self.flights.count = self.flights.count.wrapping_add(1);
        let mut watchers = vec![by];
        for (id, session) in &mut self.sessions {
            let is_near = session.body.position().can_see(here, true);
            if *id != by && is_near && session.fights.len() < MAX_WAITING {
                session.tell_own(Fight::Launched(flying.clone()));
                watchers.push(*id);
            }
        }
        self.flights.all.push(Flight {
            id: flying.id,
            load,
            from: *here,
            stage: Stage::Flies(now + flying.path.lasts),
            watchers,
        });
        flying
    }

    /// Have those hit that arrived, and take away the bolts that did a while ago.
    /// Returns whether any did either.
    pub(super) fn go_on_with_bolts(&mut self, now: f64) -> bool {
        let due = self.flights.all.extract_if(.., |flight| {
            let (Stage::Flies(at) | Stage::Burst(at)) = flight.stage;
            is_due(at, now)
        });
        let due: Vec<Flight> = due.collect();
        let is_any = !due.is_empty();
        for flight in due {
            let id = flight.id;
            match (&flight.load, flight.stage) {
                (Load::Arrow(shot), _) => {
                    self.tell_watchers(&flight, &Fight::Landed(id));
                    self.try_to_hit(now, shot.attempt(flight.from));
                    self.tell_watchers(&flight, &Fight::BurntOut(id));
                }
                (Load::Bolt(throw), Stage::Flies(_)) => {
                    self.tell_watchers(
                        &flight,
                        &Fight::Burst(id, throw.bolt, throw.spell.intensity()),
                    );
                    self.hit(now, throw, &flight.from);
                    self.flights.all.push(Flight {
                        stage: Stage::Burst(now + BURNT_OUT),
                        ..flight
                    });
                }
                (_, Stage::Burst(_)) => self.tell_watchers(&flight, &Fight::BurntOut(id)),
            }
        }
        is_any
    }

    /// How big a player or a monster is.
    fn build_of(&self, id: u32) -> Build {
        self.monsters.living(id).map_or(HUMAN, Build::of)
    }

    fn tell_watchers(&mut self, flight: &Flight, fight: &Fight) {
        for id in &flight.watchers {
            if let Some(session) = self.sessions.get_mut(id) {
                session.tell_own(fight.clone());
            }
        }
    }

    /// See whether the target resists the bolt, and what it does otherwise. Nothing, if
    /// the target or whoever threw it is dead or gone by now, or the target teleported
    /// away.
    fn hit(&mut self, now: f64, throw: &Throw, from: &Position) {
        let Throw { by, target, .. } = *throw;
        let kind = throw.bolt.kind;
        let monster = || Some(&self.monsters.living(by)?.name);
        let session = self.sessions.get(&by);
        let caster = session.map(|it| &it.avatar.name).or_else(monster);
        let (Some(caster), Some(hit)) = (caster.cloned(), self.target(now, target, kind)) else {
            return;
        };
        if !from.can_see(&hit.place, true) {
            return;
        }
        let (name, there) = (hit.name, hit.place);
        if let Err(refusal) = self.may_attack(by, target) {
            self.refuse_hit(by, target, refusal);
            return;
        }
        if self.is_shielded(target) {
            return;
        }
        self.provoke(target, by, now);
        if self.resists(&caster, target, throw.skill, hit.magic_defense) {
            let sound = Sound::ResistSpell;
            self.show_fight(&there, None, &Fight::Sound { by: target, sound });
            self.tell_caster(by, Fight::Magic(format!("{name} resists your spell")));
            return;
        }
        let is_player = self.sessions.contains_key(&target);
        let boost = if is_player {
            against_players(throw.boost)
        } else {
            throw.boost
        };
        if throw.spell.change().is_curse() {
            let spell = throw.spell.thrown_curse(throw.skill, boost);
            self.land_curse(now, by, target, name, spell);
            return;
        }
        let is_critical = roll() < CRITICAL_CHANCE;
        let is_by_player = self.sessions.contains_key(&by);
        let extra = match is_critical {
            true => throw.spell.critical(is_player && is_by_player, throw.blow),
            false => 0,
        };
        let share = match is_player && is_by_player {
            true => between_players(kind),
            false => 1.0,
        };
        // Players always hold a wand when they cast.
        let rating = self.damage_rating(now, by, true);
        let resistance = share * hit.resistance;
        let spell = &throw.spell;
        let damage = if is_by_player {
            spell.damage(roll(), extra, boost, rating, resistance)
        } else {
            spell.damage_by_monster(roll(), extra, rating, resistance)
        };
        let damage = self.soften(Harm::Spell, by, target, damage);
        // Whatever the spell was, the effect was in the middle, at this speed.
        let blood = Fight::Effect {
            on: target,
            script: splatter(&AttackHeight::Medium, there.side_of(from)),
            speed: 1.0,
        };
        self.show_fight(&there, None, &blood);
        let blow = Blow {
            by,
            name: &caster,
            kind,
            is_critical,
        };
        let [own, theirs] = throw.bolt.verbs(damage, hit.max_health);
        let critical = if is_critical { "Critical hit! " } else { "" };
        let rest = format!("for {damage} points with {}.", throw.spell.name);
        let (_, kill) = self.strike_with_magic(now, target, damage, &blow, |_| {
            Some(format!("{critical}{caster} {theirs} you {rest}"))
        });
        let news = kill.map_or_else(
            || Fight::Magic(format!("{critical}You {own} {name} {rest}")),
            Fight::Killed,
        );
        self.tell_caster(by, news);
    }

    /// A curse that a player threw hits. A monster has it from now on, but a player's has to be
    /// stored first.
    fn land_curse(&mut self, now: f64, by: u32, target: u32, name: String, spell: SpellRecord) {
        let standing = if self.sessions.contains_key(&target) {
            None
        } else {
            // It can replace one that still has a tick due. That can kill the target.
            self.regenerate(now);
            let living = self.monsters.get_mut(target);
            let Some(living) = living.filter(|it| it.is_alive()) else {
                return;
            };
            Some(living.enchant(now, &spell, by))
        };
        if let Some(session) = self.sessions.get_mut(&by) {
            session.landed_curses.push(LandedCurse {
                spell,
                target,
                name,
                standing,
            });
        }
    }

    fn tell_caster(&mut self, caster: u32, fight: Fight) {
        if let Some(session) = self.sessions.get_mut(&caster) {
            session.tell_own(fight);
        }
    }
}

impl Presence {
    /// How many seconds it is until the next bolt or arrow arrives that the player sent, or
    /// that a monster sent to them or their pet. 0 if one of the player's curses hit already.
    pub(crate) fn next_hit(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character);
        if session.is_some_and(|it| !it.landed_curses.is_empty()) {
            return Some(0.0);
        }
        let own = state.flights.all.iter();
        // Pets have no connections either.
        let player_of = |id: u32| state.monsters.owner_of(id).unwrap_or(id);
        let own = own.filter(|flight| {
            let (by, target) = (flight.load.by(), flight.load.target());
            player_of(by) == self.character
                || player_of(target) == self.character && !state.sessions.contains_key(&by)
        });
        let times = own.filter_map(|flight| match flight.stage {
            Stage::Flies(at) if is_due(at, now) => Some(0.0),
            Stage::Flies(at) => Some(at - now),
            Stage::Burst(_) => None,
        });
        times.min_by(f64::total_cmp)
    }

    /// The curses of this player that hit since the last time.
    pub(crate) fn take_landed_curses(&self) -> Vec<LandedCurse> {
        let mut state = self.world();
        let session = state.as_mut();
        let session = session.and_then(|it| it.sessions.get_mut(&self.character));
        session.map_or_else(Vec::new, |it| std::mem::take(&mut it.landed_curses))
    }

    /// Returns whether anything happened.
    pub(crate) fn go_on_with_bolts(&self, now: f64) -> bool {
        let state = self.world();
        state.is_some_and(|mut state| state.go_on_with_bolts(now))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::combat::USUAL_BLOW;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::definitions::PLAIN_CLOAK;
    use crate::killers::KillerStatus;
    use crate::skills::ENDURANCE;
    use crate::spells::temporary;
    use crate::store::{MemoryStore, Played};
    use crate::world::World;

    /// How much health someone with this much endurance loses to a bolt of flame if they're at
    /// this place when it arrives.
    fn lost_at(place: Position, endurance: u32) -> u32 {
        let spell = temporary().into_iter().find(|it| it.id == 27).unwrap();
        lost_to_bolt(&spell, [1.0, USUAL_BLOW], place, endurance)
    }

    /// The same for this spell and wand.
    fn lost_to_bolt(
        spell: &SpellRecord,
        [boost, blow]: [f32; 2],
        place: Position,
        endurance: u32,
    ) -> u32 {
        let world = Arc::new(World::new());
        let players = [(1, "Ari"), (2, "Bo")].map(|(id, name)| {
            let mut stats = CharacterStats::new();
            stats.attributes[ENDURANCE].innate = endurance;
            stats.vitals[0].innate = 1_000_000;
            stats.vitals[0].current = 1_000_000;
            let fellow = Fellow::new(id, name, &stats);
            let setup = CharacterSetup::default();
            let player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
            player.finish_loading(0.0);
            player
        });
        let mut state = world.lock();
        for session in state.sessions.values_mut() {
            session.avatar.killer_status = KillerStatus::Lite;
        }
        let throw = Throw {
            by: 1,
            target: 2,
            spell: spell.clone(),
            bolt: spell.bolt().unwrap(),
            skill: 1_000_000,
            boost,
            blow,
        };
        let here = *state.sessions[&1].body.position();
        assert_eq!(state.launch(0.0, &here, Load::Bolt(throw)).len(), 1);
        state.teleport(0.1, 2, place);
        drop(state);
        players[1].finish_loading(0.2);
        let mut state = world.lock();
        let before = state.sessions[&2].details.traits.vitals[0];
        assert!(state.go_on_with_bolts(5.0));
        before - state.sessions[&2].details.traits.vitals[0]
    }

    #[test]
    fn bolts_do_not_follow_those_who_teleport_away() {
        let mut near = Position::HOLTBURG;
        near.origin[1] += 10.0;
        assert!(lost_at(near, 10) > 0);
        let mut away = near;
        away.cell = 0x0101_0001;
        assert_eq!(lost_at(away, 10), 0);
    }

    #[test]
    fn bolts_hurt_the_enduring_less() {
        assert_eq!(taken(27, 1.0, 1000), [525, 788]);
    }

    /// What bolts of 1,000 points with this spell and wand take from Bo, critical or not.
    fn taken(spell: u16, boost: f32, endurance: u32) -> Vec<u32> {
        taken_with(spell, [boost, USUAL_BLOW], endurance)
    }

    /// The same if the wand also has this `blow`.
    fn taken_with(spell: u16, wand: [f32; 2], endurance: u32) -> Vec<u32> {
        let mut near = Position::HOLTBURG;
        near.origin[1] += 10.0;
        let spell = temporary().into_iter().find(|it| it.id == spell).unwrap();
        let spell = SpellRecord {
            least: 1000,
            most: 1000,
            ..spell
        };
        // Only 1 in 20 is critical, so that none of them are is next to impossible.
        let lost = (0..500).map(|_| lost_to_bolt(&spell, wand, near, endurance));
        Vec::from_iter(lost.collect::<BTreeSet<_>>())
    }

    /// What a player, who may be logging off, loses to many bolts of a monster, if the spell does
    /// this much.
    async fn bolts_of_a_monster(least: u32, most: u32, leaves: bool) -> BTreeSet<u32> {
        let (world, player, throw) = aimed_at_ari(least, most).await;
        if leaves {
            player.log_off(0.0).unwrap();
        }
        let mut state = world.lock();
        let health = |state: &State| state.sessions[&1].details.traits.vitals[0];
        let mut taken = BTreeSet::new();
        for _ in 0..500 {
            let before = health(&state);
            state.hit(0.0, &throw, &Position::HOLTBURG);
            taken.insert(before - health(&state));
        }
        taken
    }

    /// In the captures, players also read about a bolt of which their cloak left nothing.
    #[tokio::test]
    async fn a_cloak_can_take_all_of_a_bolt() {
        let (world, player, throw) = aimed_at_ari(150, 150).await;
        player.wear_cloak(PLAIN_CLOAK, 5);
        let mut state = world.lock();
        // Then the chance is 2.5%.
        state
            .sessions
            .get_mut(&1)
            .unwrap()
            .details
            .traits
            .max_vitals[0] = 150;
        let texts = (0..2000).find_map(|_| {
            state.hit(0.0, &throw, &Position::HOLTBURG);
            let ari = state.sessions.get_mut(&1).unwrap();
            let texts = std::mem::take(&mut ari.fights).into_iter();
            let texts = texts.filter_map(|it| match it {
                Fight::Magic(text) => Some(text),
                _ => None,
            });
            let texts: Vec<String> = texts.collect();
            (texts.len() > 1 && !texts[1].starts_with("Critical")).then_some(texts)
        });
        let [cloak, bolt] = &texts.expect("it takes some away")[..] else {
            panic!("two texts");
        };
        assert!(cloak.ends_with("down to 0!"), "{cloak}");
        assert_eq!(
            bolt,
            "Drudge Skulker singes you for 0 points with Flame Bolt I."
        );
    }

    /// Ari, and a bolt of a monster that always hits them.
    async fn aimed_at_ari(least: u32, most: u32) -> (Arc<World>, Presence, Throw) {
        let [mut drudge, ..] = crate::monsters::temporary();
        let start = Position::HOLTBURG;
        drudge.cell = start.cell;
        [drudge.x, drudge.y, drudge.z] = start.origin;
        let by = drudge.id;
        let store = MemoryStore::new().with_monsters(vec![drudge]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 10_000_000;
        stats.vitals[0].current = 10_000_000;
        let fellow = Fellow::new(1, "Ari", &stats);
        let setup = CharacterSetup::default();
        let player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
        player.finish_loading(0.0);
        let spell = temporary().into_iter().find(|it| it.id == 27).unwrap();
        let throw = Throw {
            by,
            target: 1,
            bolt: spell.bolt().unwrap(),
            spell: SpellRecord {
                least,
                most,
                ..spell
            },
            skill: 1_000_000,
            boost: 1.0,
            blow: USUAL_BLOW,
        };
        (world, player, throw)
    }

    /// As in ACE, they have no damage rating of their own, and what they do is rounded once.
    #[tokio::test]
    async fn bolts_of_monsters_do_no_more_than_the_spell() {
        let taken = bolts_of_a_monster(1001, 1001, false).await;
        assert_eq!(Vec::from_iter(taken), [1001, 1502]);
    }

    /// As Turbine said in 2002, only those with weapons and the body are.
    #[tokio::test]
    async fn not_all_bolts_are_critical_on_those_who_log_off() {
        let taken = bolts_of_a_monster(1001, 1001, true).await;
        assert_eq!(Vec::from_iter(taken), [1001, 1502]);
    }

    /// Half of the least is only for players who hit each other.
    #[tokio::test]
    async fn critical_bolts_of_monsters_add_half_of_the_most() {
        let taken = bolts_of_a_monster(1000, 1400, false).await;
        let critical: Vec<_> = taken.into_iter().filter(|it| *it > 1400).collect();
        assert!(!critical.is_empty());
        assert!(critical.iter().all(|it| *it >= 1700), "{critical:?}");
    }

    /// However good the caster is: their skill adds nothing. A wand adds half as much against
    /// players, and a critical hit half of the least, whatever the wand is.
    #[test]
    fn bolts_of_players_have_5_points_of_damage_rating() {
        assert_eq!(taken(27, 1.0, 10), [1050, 1575]);
        assert_eq!(taken(27, 1.2, 10), [1155, 1680]);
    }

    /// It only multiplies what a critical hit adds: 500 x 3, with 5% more.
    #[test]
    fn crippling_blow_makes_critical_bolts_stronger() {
        assert_eq!(taken_with(27, [1.0, 3.0], 10), [1050, 2625]);
    }

    /// Hosts can be late, and the new curse replaces the old one. That tick can also kill the
    /// monster.
    #[tokio::test]
    async fn a_curse_that_lands_takes_no_tick_from_the_old_one() {
        for (health, left) in [(1000, 981), (19, 0)] {
            let [mut drudge, ..] = crate::monsters::temporary();
            drudge.health = health;
            let id = drudge.id;
            let store = MemoryStore::new().with_monsters(vec![drudge]);
            let world = Arc::new(World::new());
            world.load_npcs(&store).await.unwrap();
            world.load_monsters(&store).await.unwrap();
            let stats = CharacterStats::new();
            let fellow = Fellow::new(1, "Ari", &stats);
            let setup = CharacterSetup::default();
            let player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
            let spell = temporary().into_iter().find(|it| it.id == 5387).unwrap();
            let land = |now| {
                let (name, spell) = ("Drudge Skulker".into(), spell.clone());
                world.lock().land_curse(now, 1, id, name, spell);
            };
            land(0.5);
            assert_eq!(player.take_landed_curses().len(), 1);
            land(5.5);
            let health = world.lock().monsters.health(id);
            assert_eq!(health.map_or(0, |it| it.0), left);
            let landed = player.take_landed_curses().len();
            assert_eq!(landed, usize::from(left > 0));
        }
    }

    /// A wand adds only half as much against players. The caster's connection stores the curse.
    #[test]
    fn a_curse_waits_for_its_caster_to_store_it() {
        let world = Arc::new(World::new());
        let players = [(1, "Ari"), (2, "Bo")].map(|(id, name)| {
            let stats = CharacterStats::new();
            let fellow = Fellow::new(id, name, &stats);
            let setup = CharacterSetup::default();
            let player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
            player.finish_loading(0.0);
            player
        });
        let mut state = world.lock();
        for session in state.sessions.values_mut() {
            session.avatar.killer_status = KillerStatus::Lite;
            session.details.age = Some((0, 0.0));
        }
        let spell = temporary().into_iter().find(|it| it.id == 5387).unwrap();
        // Bo's skill isn't enough to resist that.
        let throw = Throw {
            by: 1,
            target: 2,
            bolt: spell.bolt().unwrap(),
            spell: spell.clone(),
            skill: 100_001,
            boost: 1.5,
            blow: USUAL_BLOW,
        };
        let here = *state.sessions[&1].body.position();
        assert_eq!(state.launch(0.0, &here, Load::Bolt(throw)).len(), 1);
        drop(state);
        assert!(players[0].go_on_with_bolts(5.0));
        assert_eq!(players[1].next_hit(5.0), None);
        assert_eq!(players[0].next_hit(5.0), Some(0.0));
        let landed = players[0].take_landed_curses();
        let [curse] = &landed[..] else {
            panic!("{landed:?}");
        };
        assert_eq!((curse.target, &*curse.name), (2, "Bo"));
        assert_eq!(curse.standing, None);
        assert!((curse.spell.points - 19.0 * 101.0 * 1.25).abs() < 0.01);
        assert_eq!(players[0].next_hit(5.0), None);
        assert!(players[0].take_landed_curses().is_empty());
        // It works even if the caster is far away by then.
        let far = Position {
            cell: 0x0101_0001,
            ..here
        };
        world.lock().teleport(5.0, 1, far).unwrap();
        assert!(!far.can_see(&here, true));
        assert!(players[0].age_of_target(5.0, &curse.spell, 2).is_some());
    }

    /// As in ACE, neither helpful nor harmful ones reach anyone in a portal. Harmful ones do reach
    /// those who log off.
    #[test]
    fn who_gets_a_lasting_spell() {
        // Imperil Other I, Corruption I and Armor Other I
        for (spell, reaches_leaving) in [(25, true), (5387, true), (23, false)] {
            let spell = temporary().into_iter().find(|it| it.id == spell).unwrap();
            assert_eq!(spell.helps_others(), !reaches_leaving);
            for (leaves, is_hidden) in [(false, false), (true, false), (false, true)] {
                let world = Arc::new(World::new());
                let mut players = [(1, "Ari"), (2, "Bo")].map(|(id, name)| {
                    let stats = CharacterStats::new();
                    let fellow = Fellow::new(id, name, &stats);
                    let setup = CharacterSetup::default();
                    let played = Played::default();
                    let player = world.enter(0.0, fellow, setup, name.into(), stats, played);
                    player.set_age(0.0, 50);
                    player.finish_loading(0.0);
                    player
                });
                for session in world.lock().sessions.values_mut() {
                    session.avatar.killer_status = KillerStatus::Lite;
                }
                players[0].look(0.0);
                if leaves {
                    players[1].log_off(0.0).unwrap();
                }
                if is_hidden {
                    let mut state = world.lock();
                    let here = *state.sessions[&2].body.position();
                    state.teleport(0.0, 2, here);
                }
                let expected = !is_hidden && (!leaves || reaches_leaving);
                let age = players[0].age_of_target(0.0, &spell, 2);
                assert_eq!(age.is_some(), expected, "{}: {leaves}", spell.name);
            }
        }
    }

    /// Half of it for any player, whatever their endurance is, and half of that from another one.
    #[test]
    fn players_take_a_quarter_of_each_others_nether() {
        for endurance in [10, 1000] {
            assert_eq!(taken(5349, 1.0, endurance), [263, 394], "{endurance}");
        }
    }
}
