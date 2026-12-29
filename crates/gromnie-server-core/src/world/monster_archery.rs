//! How monsters shoot: they stand where they are, put an arrow on the bow, aim, and let it
//! go. `flights` and `State::try_to_hit` have the rest, as for players.
//!
//! TODO: Crossbows and thrown weapons. In retail, monsters also took to their fists after some
//! arrows had hit something else, which the server doesn't know.

use std::sync::Arc;

use asheron_rs::enums::{AttackHeight, DamageType, EquipMask};

use super::enchantments::clock;
use super::examine::roll;
use super::fights::{Fight, multiplied};
use super::flights::Load;
use super::foes::Stage;
use super::holding::{Held, SeenHeld};
use super::monsters::Living;
use super::shots::Shot;
use super::{Presence, Sighting, State};
use crate::bolts::{Ballistics, Build, path};
use crate::bows::{Aim, Launcher, ballistics};
use crate::combat::{Damage, pick};
use crate::enchantments::{Enchantment, Enchantments, Standing};
use crate::items::{Definition, Item, NOCKED, Stack, WORN, hand};
use crate::monsters::Monster;
use crate::movement::{Forward, Position};
use crate::spells::SpellRecord;
use crate::store::{Store, StoreError};

/// How long a monster stands there with the next arrow in its hand before it aims, in
/// seconds. In the captures of Small Shadow Children, it was 1.45 in the middle, and that
/// includes up to a tenth of a second until the server did it.
pub(super) const PAUSE: f64 = 1.4;

/// What it shoots with.
#[derive(Debug)]
pub(super) struct Bow {
    pub(super) arrow: Arc<Definition>,
    pub(super) ballistics: Ballistics,
    /// What an arrow does by itself, and what the bow multiplies that by.
    damage: Damage,
    factor: f32,
    pub(super) kind: DamageType,
    /// `Definition::weapon_time`
    time: u32,
}

/// What a monster with a bow has besides `Living`.
#[derive(Debug)]
pub(super) struct Archer {
    bow: Bow,
    /// What clients see in its hands: the bow always, and the arrow while it's ready.
    ///
    /// It never runs out of arrows. In the captures, the stack kept its number, which was around
    /// 20, after up to 11 shots.
    items: [Item; 2],
    is_nocked: bool,
    /// The spells on the bow. Those that ran out can still be here, as for the monster's own.
    spells: Enchantments,
}

impl Archer {
    pub(super) fn bow(&self) -> &Item {
        &self.items[0]
    }

    /// The spells that work on the bow now.
    pub(super) fn spells(&self, now: f64) -> Enchantments {
        self.spells.at(clock(now))
    }

    /// What an arrow does from this bow now. As for players, spells count before the bow does.
    pub(super) fn damage(&self, now: f64) -> Damage {
        let Bow { damage, factor, .. } = &self.bow;
        Damage {
            most: (damage.most + self.spells(now).item_damage()).max(0.0) * factor,
            ..*damage
        }
    }

    /// Whatever this monster needs to shoot: nothing if it holds nothing. `None` if it can't
    /// do anything with what it holds. What it holds gets this ID and the next one.
    pub(super) async fn with(
        store: &dyn Store,
        monster: &Monster,
        id: u32,
    ) -> Result<Option<Option<Self>>, StoreError> {
        if monster.holds.is_empty() {
            return Ok(Some(None));
        }
        let definitions = store.item_definitions(&monster.holds).await?;
        Ok(Self::of(definitions, id).map(Some))
    }

    fn of(definitions: Vec<Definition>, id: u32) -> Option<Self> {
        let is_bow = |it: &Definition| {
            let shoots = it.missile_speed.is_some_and(|speed| speed > 0.0);
            shoots && Launcher::of(it) == Some(Launcher::Bow)
        };
        let (bows, arrows): (Vec<_>, Vec<_>) = definitions.into_iter().partition(is_bow);
        let ([bow], [arrow]) = (&bows[..], &arrows[..]) else {
            return None;
        };
        let fits = bow.ammunition_type.is_some() && bow.ammunition_type == arrow.ammunition_type;
        let (damage, kind) = arrow.missile_damage().filter(|_| fits)?;
        let item = |id, definition: &Definition, slots: EquipMask| {
            Some(Item {
                id,
                stack: Stack::new(definition.clone(), 1)?,
                container: WORN,
                place: slots.bits(),
            })
        };
        Some(Self {
            bow: Bow {
                arrow: Arc::new(arrow.clone()),
                ballistics: ballistics(bow.missile_speed?),
                damage,
                factor: bow.damage_factor.unwrap_or(1.0),
                kind,
                time: bow.weapon_time?,
            },
            items: [
                item(id, bow, EquipMask::MISSILE_WEAPON)?,
                item(id + 1, arrow, EquipMask::AMMUNITION)?,
            ],
            is_nocked: false,
            spells: Enchantments::default(),
        })
    }

    /// Whether it has an arrow on the bow.
    pub(super) fn is_ready(&self) -> bool {
        self.is_nocked
    }

    /// What others see in its hands.
    fn in_hands(&self, by: u32, here: &Position) -> impl Iterator<Item = Held> {
        let [bow, arrow] = &self.items;
        let in_hands = [
            Some((bow, EquipMask::MISSILE_WEAPON)),
            self.is_nocked.then_some((arrow, EquipMask::AMMUNITION)),
        ];
        let position = *here;
        in_hands
            .into_iter()
            .flatten()
            .map(move |(item, slots)| Held {
                item: item.clone(),
                by,
                slots,
                hand: hand(slots).unwrap_or(NOCKED),
                position,
            })
    }

    /// The same as `holding::look`, for the monster with this ID.
    pub(super) fn look(
        &self,
        by: u32,
        here: &Position,
        seen: &mut SeenHeld,
    ) -> (Vec<u32>, Vec<Sighting>) {
        let now = self.in_hands(by, here).map(|it| (it.item.id, it.slots));
        let before = std::mem::replace(seen, now.collect());
        let gone = before.into_keys().collect::<Vec<_>>();
        let new = self.in_hands(by, here);
        let new = new.filter(|held| !gone.contains(&held.item.id));
        let new = new.map(Sighting::Holds).collect();
        let gone = gone.into_iter().filter(|id| !seen.contains_key(id));
        (gone.collect(), new)
    }
}

impl Living {
    /// Put a spell on its bow that `caster` cast, as `Living::enchant` does for the monster itself.
    /// `None` if it has none.
    pub(super) fn enchant_weapon(
        &mut self,
        now: f64,
        spell: &SpellRecord,
        caster: u32,
    ) -> Option<Standing> {
        let archer = self.archer.as_mut()?;
        archer.spells = archer.spells(now);
        let new = Enchantment::cast(spell, caster, clock(now.ceil()));
        Some(archer.spells.add_to_thing(new))
    }

    /// How good it is at evading melee attacks now. The factor of its weapon is in the
    /// monster's own number already.
    pub(super) fn melee_defense(&self, now: f64) -> u32 {
        let own = self.monster.melee_defense;
        let archer = self.archer.as_ref();
        let more = archer.map_or(0.0, |archer| archer.spells(now).item_defense());
        multiplied(own, 1.0 + more)
    }

    /// Its bow is as new again.
    pub(super) fn end_weapon_spells(&mut self) {
        if let Some(archer) = &mut self.archer {
            archer.spells = Enchantments::default();
        }
    }

    pub(super) fn put_arrow_away(&mut self) {
        if let Some(archer) = &mut self.archer {
            archer.is_nocked = false;
        }
    }
}

impl Presence {
    /// What a monster in sight has in its hand, if the client was told about it.
    pub(super) fn in_a_monsters_hand(
        &self,
        state: &State,
        here: &Position,
        id: u32,
    ) -> Option<Held> {
        let mut holders = self.seen_monsters_held.iter();
        let (by, _) = holders.find(|(_, held)| held.contains_key(&id))?;
        let seen = &self.seen_monsters;
        let (monster, _) = state.monsters.in_sight(here, seen, *by)?;
        let archer = state.monsters.get(*by)?.archer.as_ref()?;
        let mut held = archer.in_hands(*by, &monster.position);
        held.find(|it| it.item.id == id)
    }
}

impl State {
    /// Aim at a player.
    pub(super) fn shoot_at(&mut self, id: u32, target: u32, at: f64) {
        let player = self.target(at, target, DamageType::PIERCING);
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let Some((archer, player)) = living.archer.as_ref().zip(player) else {
            living.stage = None;
            return;
        };
        let ballistics = archer.bow.ballistics;
        let here = living.monster.position.facing(&player.place);
        Arc::make_mut(&mut living.monster).position = here;
        let build = Build::of(&living.monster);
        let way = path(&here, build, &player.place, player.height, ballistics);
        let aim = Aim::along(way.velocity);
        let mut state = living.moves(true);
        state.motion.forward = Some(Forward::Aim(aim));
        let until = at + Launcher::Bow.aiming_time(aim);
        living.stage = Some(Stage::Aiming { target, until });
        self.show_fight(&here, None, &Fight::Casts { monster: id, state });
    }

    /// The arrow leaves the bow, and the monster takes the next one. Nothing leaves if the
    /// player died or left.
    pub(super) fn shoot(&mut self, id: u32, target: u32, at: f64, now: f64) {
        if self.may_attack(id, target).is_err() {
            self.stand(id, Some(target), at);
            return;
        }
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let Some(archer) = &mut living.archer else {
            return;
        };
        archer.is_nocked = false;
        // ACE picks one of the heights in the combat table of humans, which has these.
        let heights = [AttackHeight::High, AttackHeight::Medium, AttackHeight::Low];
        let height = pick(&heights, roll()).cloned();
        let height = height.unwrap_or(AttackHeight::Medium);
        let shot = Shot::by_monster(
            &living.monster,
            target,
            height,
            archer.damage(now),
            &archer.bow,
        );
        let here = living.monster.position;
        living.tire(2);
        self.reload(id, Some(target), at);
        if let Some(sound) = Launcher::Bow.sound() {
            self.show_fight(&here, None, &Fight::Sound { by: id, sound });
        }
        self.launch(now, &here, Load::Arrow(shot));
        self.tell_near([here; 2], None);
    }

    /// Start to put an arrow on the bow.
    pub(super) fn reload(&mut self, id: u32, last: Option<u32>, at: f64) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        let Some(archer) = &living.archer else {
            return;
        };
        let (speed, seconds) = Launcher::Bow.reload(living.monster.quickness, archer.bow.time);
        let until = at + seconds;
        living.stage = Some(Stage::Reloading { until, last });
        let mut state = living.moves(true);
        state.motion.forward = Some(Forward::Reload(speed));
        let here = living.monster.position;
        self.show_fight(&here, None, &Fight::Roused { monster: id, state });
    }

    /// The arrow is on the bow.
    pub(super) fn nock(&mut self, id: u32, last: Option<u32>, at: f64) {
        let Some(living) = self.monsters.get_mut(id) else {
            return;
        };
        if let Some(archer) = &mut living.archer {
            archer.is_nocked = true;
        }
        self.stand(id, last, at);
    }

    /// Stand there for a moment.
    fn stand(&mut self, id: u32, last: Option<u32>, at: f64) {
        self.wait(id, at + PAUSE, last);
        if let Some(living) = self.monsters.get_mut(id) {
            let (here, state) = (living.monster.position, living.moves(true));
            self.show_fight(&here, None, &Fight::Roused { monster: id, state });
            self.tell_near([here; 2], None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::bows::{TRAINING_ARROW, YUMI};
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::monsters::{HoldRecord, MonsterRecord, temporary};
    use crate::store::{MemoryStore, Played};
    use crate::world::player_deaths::Blow;
    use crate::world::shown_items::ShownItem;
    use crate::world::{Presence, World};

    const CHILD: u32 = 0x7EDE_E104;

    /// A child that stands 10 m from where players enter, and always hits.
    fn child() -> MonsterRecord {
        let [.., child, _] = temporary();
        let [x, y, z] = Position::HOLTBURG.origin;
        MonsterRecord {
            cell: Position::HOLTBURG.cell,
            x: x + 10.0,
            y,
            z,
            melee_attack: 100_000,
            spells: Vec::new(),
            ..child
        }
    }

    async fn world() -> Arc<World> {
        world_with(child()).await
    }

    async fn world_with(monster: MonsterRecord) -> Arc<World> {
        let store = MemoryStore::new().with_monsters(vec![monster]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        assert!(world.load_monsters(&store).await.unwrap().is_empty());
        world
    }

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let mut stats = CharacterStats::new();
        stats.vitals[0].innate = 100_000;
        stats.vitals[0].current = 100_000;
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let mut player = world.enter(0.0, fellow, setup, String::new(), stats, Played::default());
        player.finish_loading(0.0);
        player.look(0.0);
        player
    }

    /// What the player sees until then, and when.
    fn pass(world: &World, player: &mut Presence, from: f64, to: f64) -> Vec<(f64, Sighting)> {
        let mut seen = Vec::new();
        for step in 1..=((to - from) * 10.0).round() as u32 {
            let now = from + f64::from(step) / 10.0;
            world.expire(now);
            seen.extend(player.look(now).into_iter().map(|it| (now, it)));
        }
        seen
    }

    fn is_shot(sighting: &Sighting) -> bool {
        matches!(sighting, Sighting::Fight(Fight::Launched(_)))
    }

    fn is_hit(sighting: &Sighting) -> bool {
        matches!(sighting, Sighting::Fight(Fight::Hurt { .. }))
    }

    /// Pass until the monster does this. Returns when that was.
    fn wait_for(
        world: &World,
        player: &mut Presence,
        from: f64,
        is_it: fn(&Sighting) -> bool,
    ) -> f64 {
        for step in 0..200 {
            let from = from + f64::from(step) / 10.0;
            let seen = pass(world, player, from, from + 0.1);
            if let Some((now, _)) = seen.iter().find(|(_, it)| is_it(it)) {
                return *now;
            }
        }
        panic!("it never did");
    }

    /// In the captures, most shots at the same player came 1.7 to 2.1 s after another.
    #[tokio::test]
    async fn a_child_shoots_as_often_as_in_the_captures() {
        let world = world().await;
        let mut player = enter(&world, 1);
        let seen = pass(&world, &mut player, 0.0, 600.0);
        let shots: Vec<f64> = seen
            .iter()
            .filter(|(_, it)| is_shot(it))
            .map(|(now, _)| *now)
            .collect();
        let between = (shots[shots.len() - 1] - shots[0]) / (shots.len() - 1) as f64;
        assert!((1.7..2.1).contains(&between), "{between}");
        let hits = seen.iter().filter(|(_, it)| is_hit(it)).count();
        assert!(shots.len() - hits <= 1, "{hits} of {}", shots.len());
    }

    #[tokio::test]
    async fn an_arrow_does_nothing_if_whoever_shot_it_is_dead() {
        let world = world().await;
        let mut player = enter(&world, 1);
        let now = wait_for(&world, &mut player, 0.0, is_shot);
        // The shot cost it some of its 70 stamina.
        assert_eq!(world.lock().monsters.get(CHILD).unwrap().stamina, 68);
        world.lock().hurt_monster(now, 1, CHILD, 1000);
        let seen = pass(&world, &mut player, now, now + 10.0);
        assert!(!seen.iter().any(|(_, it)| is_hit(it) || is_shot(it)));
        // It's gone, with its bow.
        assert!(seen.iter().any(|(_, it)| *it == Sighting::Left(CHILD)));
        assert!(player.seen_monsters_held[&CHILD].is_empty());
    }

    #[tokio::test]
    async fn a_child_that_aims_at_someone_who_dies_keeps_its_arrow() {
        let world = world().await;
        let mut player = enter(&world, 1);
        let is_aim = |it: &Sighting| {
            let Sighting::Fight(Fight::Casts { state, .. }) = it else {
                return false;
            };
            matches!(state.motion.forward, Some(Forward::Aim(_)))
        };
        let now = wait_for(&world, &mut player, 0.0, is_aim);
        let blow = Blow {
            by: CHILD,
            name: "Small Shadow Child",
            kind: DamageType::PIERCING,
            is_critical: false,
        };
        world.lock().hurt_player(now, 1, u32::MAX, &blow);
        world.expire(now + 0.3);
        let state = world.lock();
        let living = state.monsters.get(CHILD).unwrap();
        assert!(living.archer.as_ref().unwrap().is_nocked);
        assert!(matches!(living.stage, Some(Stage::Waiting { .. })));
    }

    /// It only notices players within 17 m by itself.
    #[tokio::test]
    async fn a_child_shoots_back_from_further_away() {
        let world = world_with(MonsterRecord {
            x: Position::HOLTBURG.origin[0] + 25.0,
            ..child()
        })
        .await;
        let mut player = enter(&world, 1);
        let shoots = |seen: &[(f64, Sighting)]| seen.iter().any(|(_, it)| is_shot(it));
        assert!(!shoots(&pass(&world, &mut player, 0.0, 10.0)));
        world.lock().provoke(CHILD, 1, 10.0);
        assert!(shoots(&pass(&world, &mut player, 10.0, 20.0)));
    }

    /// Shock Wave I reaches 30 m from someone who isn't good at it.
    #[tokio::test]
    async fn an_archer_shoots_at_someone_whom_its_spell_does_not_reach() {
        let [_, _, golem, ..] = temporary();
        let mut spells = golem.spells;
        spells[0].chance = 1.0;
        let child = child();
        let archer = MonsterRecord {
            x: child.x + 30.0,
            awareness: 60.0,
            home_radius: 60.0,
            war_magic: 0,
            spells,
            ..child
        };
        let world = world_with(archer).await;
        let mut player = enter(&world, 1);
        wait_for(&world, &mut player, 0.0, is_shot);
    }

    /// Someone who comes later sees both in its hands, and so does someone who comes back.
    #[tokio::test]
    async fn everyone_sees_what_a_child_holds() {
        let world = world().await;
        let mut player = enter(&world, 1);
        let is_nocked = |it: &Sighting| matches!(it, Sighting::Holds(held) if held.hand == NOCKED);
        wait_for(&world, &mut player, 0.0, is_nocked);
        let other = enter(&world, 2);
        assert_eq!(other.seen_monsters_held[&CHILD].len(), 2);
        assert_eq!(player.seen_monsters_held[&CHILD].len(), 2);
        // Clients can ask about them.
        for id in other.seen_monsters_held[&CHILD].keys() {
            let shown = other.shown_item(*id);
            let is_held = |held: &Held| held.item.id == *id && held.by == CHILD;
            assert!(matches!(&shown, Some(ShownItem::Held(held)) if is_held(held)));
        }
        assert_eq!(other.shown_item(CHILD), None);
    }

    #[tokio::test]
    async fn monsters_that_cannot_shoot_with_what_they_hold_are_left_out() {
        // A bow without arrows, arrows without a bow, a dagger, and something that isn't there
        for holds in [
            &[YUMI][..],
            &[TRAINING_ARROW],
            &[314, TRAINING_ARROW],
            &[YUMI, 99_999],
        ] {
            let mut child = child();
            child.holds = holds
                .iter()
                .map(|item| HoldRecord { item: *item })
                .collect();
            let store = MemoryStore::new().with_monsters(vec![child]);
            let world = World::new();
            world.load_npcs(&store).await.unwrap();
            let problems = world.load_monsters(&store).await.unwrap();
            assert_eq!(problems, ["UNUSABLE_MONSTER 0x7EDEE104"], "{holds:?}");
        }
    }

    fn spell(id: u16) -> SpellRecord {
        let mut known = crate::spells::temporary().into_iter();
        known.find(|it| it.id == id).unwrap()
    }

    /// That's as for players. The Yumi multiplies the damage of its arrows.
    #[tokio::test]
    async fn spells_on_the_bow_of_a_child_make_it_worse_for_a_minute() {
        let world = world().await;
        let mut state = world.lock();
        let child = state.monsters.get_mut(CHILD).unwrap();
        let own = child.monster.melee_defense;
        let most = |child: &Living, now| child.archer.as_ref().unwrap().damage(now).most;
        let factor = child.archer.as_ref().unwrap().bow.factor;
        let before = most(child, 0.0);
        for id in [36, 1606] {
            child.enchant_weapon(5.0, &spell(id), 1).unwrap();
        }
        assert!((before - most(child, 5.0) - 2.0 * factor).abs() < 0.001);
        assert_eq!(
            child.melee_defense(5.0),
            (f64::from(own) * 0.97).round() as u32
        );
        assert_eq!(most(child, 66.0), before);
        assert_eq!(child.melee_defense(66.0), own);
        let far_more = SpellRecord {
            points: -1000.0,
            ..spell(36)
        };
        child.enchant_weapon(70.0, &far_more, 1).unwrap();
        assert_eq!(most(child, 70.0), 0.0);
        // The next child has a new one.
        child.revive();
        assert_eq!(most(child, 71.0), before);
    }

    /// As for other items, and unlike for the child itself.
    #[tokio::test]
    async fn a_stronger_spell_on_the_bow_of_a_child_surpasses_one_that_is_cast_again() {
        let world = world().await;
        let mut state = world.lock();
        let child = state.monsters.get_mut(CHILD).unwrap();
        let weak = spell(36);
        let strong = SpellRecord {
            id: 1,
            power: weak.power + 1,
            ..weak.clone()
        };
        let standings = [&weak, &strong, &weak].map(|it| child.enchant_weapon(0.0, it, 1));
        let expected = [
            Standing::Alone,
            Standing::Surpasses(36),
            Standing::SurpassedBy(1),
        ];
        assert_eq!(standings, expected.map(Some));
    }

    /// Everyone who knows the bow.
    #[tokio::test]
    async fn others_see_and_hear_spells_on_the_bow_of_a_child() {
        let world = world().await;
        let mut player = enter(&world, 1);
        let bow = {
            let state = world.lock();
            let child = state.monsters.get(CHILD).unwrap();
            child.archer.as_ref().unwrap().bow().id
        };
        let seen = [
            super::super::casting::effect(bow, 0x3A, 0.0),
            Fight::Sound {
                by: bow,
                sound: asheron_rs::enums::Sound::ResistSpell,
            },
        ];
        for fight in seen {
            let show = |player: &mut Presence| {
                world.lock().show_fight(&Position::HOLTBURG, None, &fight);
                player.look(0.0).contains(&Sighting::Fight(fight.clone()))
            };
            assert!(show(&mut player));
            let known = player.seen_monsters_held.remove(&CHILD).unwrap();
            assert!(!show(&mut player), "their client doesn't know it");
            player.seen_monsters_held.insert(CHILD, known);
        }
    }
}
