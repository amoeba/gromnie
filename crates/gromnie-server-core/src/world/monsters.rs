//! What monsters are to players: which ones they see, and how healthy those are.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use super::chases::Whereabouts;
use super::clinging::Cling;
use super::deaths::{Fate, Harm};
use super::fights::Watched;
use super::flights::FIRST_HELD_ID;
use super::foes::Stage;
use super::holding::SeenHeld;
use super::monster_archery::Archer;
use super::monster_magic::{KnownSpell, Plan};
use super::pets::Bond;
use super::view::{Shown, Viewer};
use super::{Presence, Sighting, World};
use crate::enchantments::Enchantments;
use crate::items::definitions::{Definition, by_class};
use crate::looks::clothing::ClothingTables;
use crate::monsters::Monster;
use crate::movement::Position;
use crate::regeneration::Regeneration;
use crate::store::{Store, StoreError};
use crate::treasure::AllDetails;

/// A monster in the world, and what happened to it.
pub(super) struct Living {
    pub(super) monster: Arc<Monster>,
    /// What it was like at first, at its home. It turns around in fights, and runs after
    /// players.
    pub(super) placed: Arc<Monster>,
    pub(super) health: u32,
    pub(super) stamina: u32,
    pub(super) mana: u32,
    pub(super) fate: Fate,
    pub(super) harm: Harm,
    /// What it does, if it's in a fight.
    pub(super) stage: Option<Stage>,
    /// What it casts sometimes.
    pub(super) spells: Vec<Arc<KnownSpell>>,
    /// What it needs to shoot, if it does that.
    pub(super) archer: Option<Archer>,
    /// Whom it stays with, at the start of a swing.
    pub(super) cling: Option<Cling>,
    /// How it attacks next, if it knows that already.
    pub(super) plan: Option<Plan>,
    /// Whether it's in the stance for fighting.
    pub(super) is_roused: bool,
    /// Whether it ran at someone since it was calm: then it turns faster.
    pub(super) has_run: bool,
    /// The number of its latest motion.
    pub(super) motions: u16,
    /// How often clients were told where it is.
    pub(super) positions: u16,
    /// When it does something else, if it's calm then.
    pub(super) idles_at: f64,
    /// Who attacked it since it was calm.
    pub(super) provoked_by: BTreeSet<u32>,
    pub(super) regeneration: Regeneration,
    /// The spells on it. Those that ran out can still be here: see `Living::affected_by`.
    pub(super) enchantments: Enchantments,
    /// Whose pet it is, if it's one.
    pub(super) bond: Option<Bond>,
}

/// All monsters and pets, by ID.
#[derive(Default)]
pub(super) struct Monsters(pub(super) BTreeMap<u32, Living>);

impl Monsters {
    /// Whether this is the ID of a monster, even if that's dead.
    pub(super) fn has(&self, id: u32) -> bool {
        self.0.contains_key(&id)
    }

    pub(super) fn is_alive(&self, id: u32) -> bool {
        self.0.get(&id).is_some_and(Living::is_alive)
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Living> {
        self.0.values()
    }

    pub(super) fn all_mut(&mut self) -> impl Iterator<Item = &mut Living> {
        self.0.values_mut()
    }

    pub(super) fn get(&self, id: u32) -> Option<&Living> {
        self.0.get(&id)
    }

    pub(super) fn get_mut(&mut self, id: u32) -> Option<&mut Living> {
        self.0.get_mut(&id)
    }

    /// What there is to know about a living monster.
    pub(super) fn living(&self, id: u32) -> Option<&Monster> {
        let living = self.0.get(&id).filter(|it| it.is_alive())?;
        Some(&living.monster)
    }

    /// How far each living monster reaches from its center.
    pub(super) fn radii(&self) -> impl Iterator<Item = (u32, f64)> {
        let living = self.0.iter().filter(|(_, it)| it.is_alive());
        living.map(|(id, it)| (*id, it.monster.legs.radius))
    }

    /// How healthy a monster is, and the most that it can be.
    pub(super) fn health(&self, id: u32) -> Option<(u32, u32)> {
        let living = self.0.get(&id).filter(|it| it.is_alive())?;
        Some((living.health, living.monster.max_health))
    }

    /// The monsters that do something, and those that could, as one of `foes` is
    /// close enough.
    pub(super) fn in_a_fight_or_near(&self, foes: &[Whereabouts]) -> Vec<u32> {
        let busy = self.0.iter().filter(|(_, living)| living.is_busy(foes));
        busy.map(|(id, _)| *id).collect()
    }

    pub(super) fn insert(&mut self, living: Living) {
        self.0.insert(living.monster.id, living);
    }

    pub(super) fn remove(&mut self, id: u32) -> Option<Living> {
        self.0.remove(&id)
    }

    /// What changed in what `viewer` sees, who saw `seen` before. `vanishes` tells whether they
    /// see the effect of someone who was teleported away, as pets leave with their owners. Nobody
    /// sees that of their own character.
    pub(super) fn look(
        &self,
        viewer: &Viewer,
        seen: &mut BTreeMap<u32, Shown>,
        seen_held: &mut BTreeMap<u32, SeenHeld>,
        vanishes: impl Fn(u32) -> bool,
    ) -> Vec<Sighting> {
        let mut sightings = Vec::new();
        let is_leaving = |living: &Living| living.bond.as_ref().is_some_and(|it| it.is_leaving);
        // Only pets are ever gone for good.
        seen.retain(|id, _| {
            let living = self.0.get(id);
            let is_there = living.is_some_and(|it| {
                !is_leaving(it) || it.bond.as_ref().is_some_and(|it| vanishes(it.owner))
            });
            if !is_there {
                sightings.push(Sighting::Left(*id));
            }
            is_there
        });
        for (id, living) in self.0.iter().filter(|(_, it)| !is_leaving(it)) {
            let news = living.look(*id, viewer, seen);
            let Some(archer) = &living.archer else {
                sightings.extend(news);
                continue;
            };
            let held = seen_held.entry(*id).or_default();
            let is_known = seen.get(id).is_some_and(|it| !it.is_forgotten(viewer.now));
            let here = &living.monster.position;
            match &news {
                // The client drops what it held too.
                Some(Sighting::Left(_)) => held.clear(),
                // It may still know what it held before.
                Some(_) => {
                    let before = std::mem::take(held);
                    sightings.extend(before.into_keys().map(Sighting::PutAway));
                }
                None => {}
            }
            sightings.extend(news);
            if is_known {
                let (gone, new) = archer.look(*id, here, held);
                sightings.extend(gone.into_iter().map(Sighting::PutAway));
                sightings.extend(new);
            }
        }
        sightings
    }

    /// The monster with this ID and its health, if it's among those `seen` before
    /// and someone at `here` still sees it.
    pub(super) fn in_sight(
        &self,
        here: &Position,
        seen: &BTreeMap<u32, Shown>,
        id: u32,
    ) -> Option<(Arc<Monster>, u32)> {
        let living = self.0.get(&id)?;
        if matches!(living.fate, Fate::Dead(_)) {
            return None;
        }
        let sees = seen.contains_key(&id) && here.can_see(&living.monster.position, true);
        sees.then(|| (living.monster.clone(), living.health))
    }
}

impl Living {
    /// A creature that's as well as it can be, and calm, at its home.
    pub(super) fn new(monster: Monster) -> Self {
        let monster = Arc::new(monster);
        Self {
            placed: monster.clone(),
            health: monster.max_health,
            stamina: monster.max_stamina,
            mana: monster.max_mana,
            fate: Fate::Alive,
            harm: Harm::default(),
            stage: None,
            spells: Vec::new(),
            archer: None,
            plan: None,
            is_roused: false,
            has_run: false,
            motions: 0,
            positions: 0,
            idles_at: 0.0,
            cling: None,
            provoked_by: BTreeSet::new(),
            regeneration: Regeneration::default(),
            enchantments: Enchantments::default(),
            bond: None,
            monster,
        }
    }

    /// What changed about whether `viewer` sees it.
    fn look(&self, id: u32, viewer: &Viewer, seen: &mut BTreeMap<u32, Shown>) -> Option<Sighting> {
        match self.fate {
            Fate::Alive => {}
            // Nobody has to get to know it anymore.
            Fate::Dying(_) if seen.contains_key(&id) => {}
            Fate::Dying(_) => return None,
            Fate::Dead(_) => return seen.remove(&id).map(|_| Sighting::Left(id)),
        }
        let appeared = || match &self.bond {
            Some(bond) => Sighting::PetAppeared(self.monster.clone(), self.bearing(), bond.owner),
            None => Sighting::MonsterAppeared(self.monster.clone(), self.bearing()),
        };
        viewer.look_at(id, &self.monster.position, seen, appeared)
    }
}

impl World {
    /// What's different about each item that treasure can be, for those that are in
    /// `definitions`. Their icons depend on what items look like, and their magic on the spells.
    pub(super) async fn treasure_details(
        &self,
        store: &dyn Store,
        definitions: &HashMap<u32, Arc<Definition>>,
    ) -> Result<AllDetails, StoreError> {
        self.load_item_looks(store).await?;
        let nothing = ClothingTables::new();
        let looks = self.item_looks.tables().unwrap_or(&nothing);
        let spells = self.spells(store).await?;
        let records = store.treasure_details().await?.into_iter();
        let details = records.filter_map(|record| {
            let definition = definitions.get(&record.item)?;
            let details = record.details(definition, looks, spells).map(Arc::new);
            Some(((record.tier, record.item), details))
        });
        Ok(details.collect())
    }

    /// Load the monsters unless the world has them already. Without the NPCs, this
    /// does nothing, as it isn't clear which IDs are free then. Returns what's
    /// wrong with those that are left out, as lines for the log.
    pub(crate) async fn load_monsters(&self, store: &dyn Store) -> Result<Vec<String>, StoreError> {
        let mut known = self.monsters_known.lock().await;
        if *known || !self.npcs.are_loaded() {
            return Ok(Vec::new());
        }
        let mut problems = Vec::new();
        let mut monsters = BTreeMap::new();
        let (pets, records): (Vec<_>, Vec<_>) = store
            .monsters()
            .await?
            .into_iter()
            .partition(|it| it.id == 0);
        let mut kinds = HashMap::new();
        for record in pets {
            let class = record.class;
            match record.pet() {
                Some(pet) => drop(kinds.insert(class, Arc::new(pet))),
                None => problems.push(format!("UNUSABLE_PET {class}")),
            }
        }
        let items = records.iter().flat_map(|record| {
            let drops = record.drops.iter().map(|drop| drop.item);
            let parts = [&record.mundane, &record.plain, &record.magic];
            let treasure = parts.into_iter().flat_map(|part| &part.items);
            drops.chain(treasure.map(|it| it.item))
        });
        let mut dropped: Vec<u32> = items.collect();
        dropped.sort_unstable();
        dropped.dedup();
        let dropped = match dropped.is_empty() {
            true => HashMap::new(),
            false => by_class(store.item_definitions(&dropped).await?),
        };
        // Many monsters share a type, so one wrong row leaves out all of them.
        let types = records.iter().filter(|it| it.treasure != 0);
        let unusable = types.filter(|it| {
            let parts = [&it.mundane, &it.plain, &it.magic];
            parts.iter().any(|part| part.treasure().is_none())
        });
        let unusable: BTreeSet<u32> = unusable.map(|it| it.treasure).collect();
        problems.extend(unusable.iter().map(|it| format!("UNUSABLE_TREASURE {it}")));
        let details = match records.iter().any(|it| it.treasure != 0) {
            true => self.treasure_details(store, &dropped).await?,
            false => AllDetails::new(),
        };
        let unusable = details.iter().filter(|(_, it)| it.is_none());
        problems.extend(
            unusable.map(|((tier, item), _)| format!("UNUSABLE_TREASURE_ITEM {tier} {item}")),
        );
        for record in records {
            let id = record.id;
            let monster = record.monster().filter(|_| self.npcs.get(id).is_none());
            let Some(mut monster) = monster else {
                problems.push(format!("UNUSABLE_MONSTER 0x{id:08X}"));
                continue;
            };
            monster.weigh_drops(&dropped, &details);
            let Some(spells) = self.spells.known_by(store, &monster).await? else {
                problems.push(format!("UNUSABLE_MONSTER 0x{id:08X}"));
                continue;
            };
            // The IDs only have to be free: nothing is stored about these.
            let next = FIRST_HELD_ID + 2 * monsters.len() as u32;
            let Some(archer) = Archer::with(store, &monster, next).await? else {
                problems.push(format!("UNUSABLE_MONSTER 0x{id:08X}"));
                continue;
            };
            let living = Living {
                spells,
                archer,
                ..Living::new(monster)
            };
            monsters.insert(id, living);
        }
        let mut state = self.lock();
        // There are no pets yet, as nobody could summon any without `kinds`.
        state.monsters = Monsters(monsters);
        state.pets.set_kinds(kinds);
        // If this failed before, there can be players already.
        for session in state.sessions.values_mut() {
            session.tell_about_players();
        }
        *known = true;
        Ok(problems)
    }
}

/// How much of its health something has, from 0 to 1.
pub(super) fn share(health: u32, max: u32) -> f32 {
    (f64::from(health) / f64::from(max.max(1))).clamp(0.0, 1.0) as f32
}

impl Presence {
    /// The player selected something, or nothing with 0. Returns the health of a
    /// player, an NPC or a monster that's in sight, from 0 to 1, or `None` if
    /// there's nothing to tell. If it's a player or a monster, the player hears about it
    /// from now on.
    pub(crate) fn select(&self, now: f64, target: u32) -> Option<f32> {
        let mut state = self.world()?;
        let state = &mut *state;
        let session = state.sessions.get_mut(&self.character)?;
        session.watched = None;
        let here = *session.body.position();
        if self.npc_in_sight(&here, target).is_some() {
            return Some(1.0);
        }
        let monster = state.monsters.in_sight(&here, &self.seen_monsters, target);
        let (health, max) = match monster {
            Some((monster, health)) => (health, monster.max_health),
            None if target == self.character => session.health(),
            None => self.player_in_sight(state, &here, target)?.health(),
        };
        if let Some(session) = state.sessions.get_mut(&self.character) {
            session.watched = Some(Watched::new(now, target, health));
        }
        Some(share(health, max))
    }
}
