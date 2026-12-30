//! What NPCs are to players: whom they see, and whom they can use.

use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use asheron_rs::enums::EmoteCategory;
use tokio::sync::OnceCell;

use super::errands::NPC_RADIUS;
use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State, World};
use crate::fixtures::Fixture;
use crate::items::Stack;
use crate::items::definitions::by_class;
use crate::movement::{Position, Snapshot};
use crate::npc_emotes::{MAX_DURATION, reactions};
use crate::npcs::Npc;
use crate::portals::Portal;
use crate::store::{Store, StoreError};
use crate::vendors::GoodsIds;

/// How often an account can use something: this many times at once, and then
/// once per interval, in seconds.
pub(super) const USES: (u32, f64) = (5, 1.0);

/// All NPCs, by ID. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Npcs(AssertUnwindSafe<OnceCell<BTreeMap<u32, Arc<Npc>>>>);

impl Npcs {
    fn all(&self) -> impl Iterator<Item = &Arc<Npc>> {
        self.0.get().into_iter().flat_map(BTreeMap::values)
    }

    pub(super) fn are_loaded(&self) -> bool {
        self.0.initialized()
    }

    pub(super) fn get(&self, id: u32) -> Option<&Arc<Npc>> {
        self.0.get()?.get(&id)
    }

    /// What changed in what `viewer` sees, who saw `seen` before.
    pub(super) fn look(
        &self,
        viewer: &Viewer,
        poses: &Poses,
        seen: &mut BTreeMap<u32, Shown>,
    ) -> Vec<Sighting> {
        let look = |npc: &Arc<Npc>| {
            let appeared = || Sighting::NpcAppeared(npc.clone(), poses.state_of(npc));
            viewer.look_at(npc.id, &npc.position, seen, appeared)
        };
        self.all().filter_map(look).collect()
    }
}

/// How an NPC stands, if it ever moved.
#[derive(Clone, Copy, Debug)]
struct Pose {
    /// Where it was put, but facing the way that it does now.
    position: Position,
    /// How often it moved, and how often clients were told where it is.
    motions: u16,
    positions: u16,
}

impl Pose {
    fn of(npc: &Npc) -> Self {
        Self {
            position: npc.position,
            motions: 0,
            positions: 0,
        }
    }
}

/// Those of all NPCs that moved, by their IDs. NPCs stay where they are, but they turn to players.
#[derive(Debug, Default)]
pub(super) struct Poses(BTreeMap<u32, Pose>);

impl Poses {
    fn state_of(&self, npc: &Npc) -> Snapshot {
        let pose = self.0.get(&npc.id).copied();
        let pose = pose.unwrap_or_else(|| Pose::of(npc));
        let mut state = Snapshot::at(pose.position);
        state.sequences.movement = pose.motions;
        state.sequences.position = pose.positions;
        state
    }
}

impl World {
    /// Load the NPCs unless the world has them already. Returns what's wrong with
    /// those that clients can't be told about, which are left out, as lines for
    /// the log.
    ///
    /// If this failed before, there can be players already. They're told, wherever
    /// they are.
    pub(crate) async fn load_npcs(&self, store: &dyn Store) -> Result<Vec<String>, StoreError> {
        let mut problems = Vec::new();
        let load = async {
            let records = store.npcs().await?;
            let shops = records.iter().filter_map(|npc| npc.shop.as_ref());
            let mut classes: Vec<u32> = shops.flat_map(|shop| shop.goods.clone()).collect();
            let emotes = records.iter().flat_map(|npc| &npc.emotes);
            classes.extend(emotes.flat_map(|emote| [emote.item, emote.gift]));
            classes.sort_unstable();
            classes.dedup();
            let definitions = match classes.is_empty() {
                true => HashMap::new(),
                false => by_class(store.item_definitions(&classes).await?),
            };
            let (contracts, unknown) = self.contracts(store).await?;
            problems.extend(unknown);
            let mut ids = GoodsIds::default();
            let mut npcs = BTreeMap::new();
            for mut record in records {
                let id = record.id;
                let shop = record.shop.take();
                let emotes = std::mem::take(&mut record.emotes);
                let Some(mut npc) = record.npc() else {
                    problems.push(format!("UNUSABLE_NPC 0x{id:08X}"));
                    continue;
                };
                if let Some(shop) = shop {
                    match shop.shop(&definitions, &mut ids) {
                        Some((shop, unknown)) => {
                            npc.shop = Some(shop);
                            if !unknown.is_empty() {
                                problems.push(format!("UNKNOWN_GOODS of 0x{id:08X}: {unknown:?}"));
                            }
                        }
                        None => problems.push(format!("UNUSABLE_SHOP of 0x{id:08X}")),
                    }
                }
                let mut all = reactions(emotes, &definitions, contracts);
                if npc.shop.is_none() {
                    npc.wants = all.wants;
                    npc.used = all.used;
                } else {
                    let give = EmoteCategory::GiveEmoteCategory as u32;
                    let used = EmoteCategory::UseEmoteCategory as u32;
                    let wants = all.wants.iter().map(|wanted| (give, wanted.item));
                    let sets = wants.chain(all.used.map(|_| (used, 0)));
                    let sets = sets.map(|(category, item)| (category, item, String::new()));
                    all.unusable.extend(sets);
                }
                for (category, item, quest) in all.unusable {
                    let what = format!("category {category}, item {item}, quest {quest:?}");
                    problems.push(format!("UNUSABLE_EMOTES of 0x{id:08X}: {what}"));
                }
                npcs.insert(id, Arc::new(npc));
            }
            Ok(npcs)
        };
        let mut is_new = false;
        let load = async {
            let npcs = load.await?;
            is_new = true;
            Ok(npcs)
        };
        self.npcs.0.get_or_try_init(|| load).await?;
        if is_new {
            let mut state = self.lock();
            for session in state.sessions.values_mut() {
                session.tell_about_players();
            }
        }
        Ok(problems)
    }
}

impl State {
    /// How an NPC stands now.
    pub(super) fn state_of_npc(&self, npc: &Npc) -> Snapshot {
        self.poses.state_of(npc)
    }

    /// Have an NPC start with another motion, facing someone at `there` if that's given. Clients also
    /// hear where it is.
    pub(super) fn npc_moves(&mut self, npc: &Npc, there: Option<&Position>) -> Snapshot {
        let pose = self.poses.0.entry(npc.id).or_insert_with(|| Pose::of(npc));
        if let Some(there) = there {
            pose.position = pose.position.facing(there);
        }
        pose.motions = pose.motions.wrapping_add(1);
        pose.positions = pose.positions.wrapping_add(1);
        self.poses.state_of(npc)
    }

    /// An NPC turns to someone at `there`, which clients were told already.
    pub(super) fn npc_faces(&mut self, npc: &Npc, there: &Position) {
        let pose = self.poses.0.entry(npc.id).or_insert_with(|| Pose::of(npc));
        pose.position = pose.position.facing(there);
    }

    fn is_talking(&self, now: f64, npc: u32) -> bool {
        match self.talking.get(&npc) {
            None => false,
            Some(None) => true,
            // If the clock went back a lot, it doesn't count anymore.
            Some(Some(until)) => {
                let left = until - now;
                left > 0.0 && left <= MAX_DURATION
            }
        }
    }
}

/// Keeps everyone else from using an NPC that has a lot to say, and from giving it
/// something. If this is dropped before
/// `until` is called, the NPC is free again.
#[must_use]
pub(crate) struct Talking {
    world: Arc<World>,
    npc: u32,
    is_known: bool,
}

impl Talking {
    /// What the player gets is stored, and the NPC talks until then.
    pub(crate) fn until(mut self, end: f64) {
        self.world.lock().talking.insert(self.npc, Some(end));
        self.is_known = true;
    }
}

impl Drop for Talking {
    fn drop(&mut self) {
        if !self.is_known {
            self.world.lock().talking.remove(&self.npc);
        }
    }
}

/// What came of using something.
#[derive(Debug, PartialEq)]
pub(crate) enum Used {
    /// The player sees nothing with that ID that can be used. This says the same
    /// about what's out of sight, or doesn't exist.
    Nothing,
    TooFar,
    Npc(Arc<Npc>),
    Portal(Arc<Portal>),
    Fixture(Arc<Fixture>),
}

impl Presence {
    /// The NPC with this ID, if the client was told about it and it's in sight
    /// of someone at `here`.
    pub(super) fn npc_in_sight(&self, here: &Position, id: u32) -> Option<Arc<Npc>> {
        let npc = self.world.npcs.get(id)?;
        let sees = self.seen_npcs.contains_key(&id) && here.can_see(&npc.position, true);
        sees.then(|| npc.clone())
    }

    /// One of what a vendor in sight of someone at `here` sells, by the good's ID.
    pub(super) fn good_in_sight(&self, here: &Position, id: u32) -> Option<Stack> {
        let vendors = self.seen_npcs.keys();
        let mut vendors = vendors.filter_map(|vendor| self.npc_in_sight(here, *vendor));
        vendors.find_map(|vendor| {
            let mut goods = vendor.shop.as_ref()?.goods.iter();
            let good = goods.find(|good| good.id == id)?;
            Some(Stack {
                definition: good.definition.clone(),
                amount: 1,
                uses: None,
                own: None,
            })
        })
    }

    /// Whether the account may use something now. If so, that counts as one use,
    /// whatever it is. Returns `None` if another connection plays the character
    /// now.
    pub(crate) fn allow_use(&self, now: f64) -> Option<bool> {
        let mut state = self.world()?;
        let account = state.sessions.get(&self.character)?.account.clone();
        Some(state.uses.allow(now, &account))
    }

    /// Whether this NPC still talks to someone.
    pub(crate) fn is_talking(&self, now: f64, npc: u32) -> bool {
        self.world().is_some_and(|state| state.is_talking(now, npc))
    }

    /// Keep everyone else from talking to this NPC. Returns `None` if it's
    /// busy already.
    ///
    /// In retail captures, NPCs also refused what others gave them while they
    /// talked to someone, and said nothing else to a player who used them again.
    pub(crate) fn start_talk(&self, now: f64, npc: u32) -> Option<Talking> {
        let mut state = self.world()?;
        if state.is_talking(now, npc) {
            return None;
        }
        state.talking.insert(npc, None);
        Some(Talking {
            world: self.world.clone(),
            npc,
            is_known: false,
        })
    }

    /// Find something in the world that the client named, to use it once
    /// [`allow_use`](Self::allow_use) says so. Deals with vendors have another
    /// limit. This changes nothing. Returns `None` if another connection plays the character now.
    pub(crate) fn use_object(&self, target: u32) -> Option<Used> {
        let state = self.world()?;
        let here = *state.sessions.get(&self.character)?.body.position();
        if let Some(portal) = self.portal_in_sight(&state, &here, target) {
            return Some(match here.can_use(&portal.position, portal.use_radius()) {
                true => Used::Portal(portal),
                false => Used::TooFar,
            });
        }
        if let Some(fixture) = self.fixture_in_sight(&here, target) {
            let radius = fixture.kind.use_radius_from_center().unwrap_or_default();
            return Some(match here.can_use(&fixture.position, radius) {
                true => Used::Fixture(fixture),
                false => Used::TooFar,
            });
        }
        Some(match self.npc_in_sight(&here, target) {
            None => Used::Nothing,
            Some(npc) if !here.can_use(&npc.position, NPC_RADIUS) => Used::TooFar,
            Some(npc) => Used::Npc(npc),
        })
    }
}
