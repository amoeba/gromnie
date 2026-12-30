//! What NPCs are to players: whom they see, and whom they can use.

use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use asheron_rs::enums::{Command, EmoteCategory};
use tokio::sync::OnceCell;

use super::casting::TURNING_SPEED;
use super::errands::NPC_RADIUS;
use super::examine::roll;
use super::fights::{Fight, is_due};
use super::foes::SMALLEST_TURN;
use super::view::{Shown, Viewer};
use super::{Presence, Sighting, State, World};
use crate::fixtures::Fixture;
use crate::items::Stack;
use crate::items::definitions::by_class;
use crate::movement::{Position, Snapshot};
use crate::npc_emotes::{Gestures, MAX_DURATION, reactions};
use crate::npcs::Npc;
use crate::portals::Portal;
use crate::store::{Store, StoreError};
use crate::vendors::GoodsIds;

/// How often an account can use something: this many times at once, and then
/// once per interval, in seconds.
pub(super) const USES: (u32, f64) = (5, 1.0);

/// How long after the last thing that it did for a customer a vendor turns back, in seconds: at
/// least this long, and up to that much longer. In the captures, it was from 1.96 to 4.06 in 296
/// cases, evenly spread.
const LINGERS: (f64, f64) = (2.0, 2.0);
/// The longest that an NPC can take to turn, which is halfway around.
const LONGEST_TURN: f64 = std::f64::consts::PI / TURNING_SPEED;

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
    /// When it looks there, if it still turns.
    turns_until: f64,
}

impl Pose {
    fn of(npc: &Npc) -> Self {
        Self {
            position: npc.position,
            motions: 0,
            positions: 0,
            turns_until: 0.0,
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

/// The vendors who look at a customer, and when each turns back.
#[derive(Debug, Default)]
pub(super) struct Attentive(BTreeMap<u32, (Arc<Npc>, f64)>);

impl Attentive {
    /// Something else will tell when it does.
    pub(super) fn forget(&mut self, vendor: u32) {
        self.0.remove(&vendor);
    }

    #[cfg(test)]
    pub(super) fn turns_back(&self, vendor: u32) -> Option<f64> {
        self.0.get(&vendor).map(|(_, at)| *at)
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
                let mut emotes = std::mem::take(&mut record.emotes);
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
                let mut lost_gestures = None;
                if npc.shop.is_some() {
                    let category = EmoteCategory::VendorEmoteCategory as u32;
                    let gestures = emotes.extract_if(.., |emote| emote.category == category);
                    match Gestures::new(&gestures.collect::<Vec<_>>()) {
                        Some(gestures) => npc.gestures = gestures,
                        None => lost_gestures = Some((category, 0, String::new())),
                    }
                }
                let mut all = reactions(emotes, &definitions, contracts);
                all.unusable.extend(lost_gestures);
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

    /// How many seconds it still takes until this NPC looks where it turns to.
    pub(super) fn turns_for(&self, npc: u32, now: f64) -> f64 {
        let left = self.poses.0.get(&npc).map(|pose| pose.turns_until - now);
        left.filter(|left| (0.0..=LONGEST_TURN).contains(left))
            .unwrap_or(0.0)
    }

    /// The player's character has the attention of this NPC. Returns how long it takes until it
    /// looks there.
    fn turn_npc(&mut self, at: f64, npc: &Arc<Npc>, target: u32) -> f64 {
        let session = self.sessions.get(&target);
        let Some(there) = session.map(|session| *session.body.position()) else {
            return 0.0;
        };
        // It turns to whoever paid for a service.
        if self.is_serving(npc.id) {
            return 0.0;
        }
        // Clients turn it from where it looked before.
        let state = self.npc_moves(npc, None);
        let is_vendor = npc.shop.is_some();
        self.show_fight(
            &npc.position,
            None,
            &match is_vendor {
                true => Fight::Turn {
                    by: npc.id,
                    state,
                    target,
                },
                false => Fight::Faces {
                    npc: npc.id,
                    state,
                    target,
                },
            },
        );
        // It can still be on its way to look at someone else.
        let left = self.turns_for(npc.id, at);
        let pose = self.poses.0.entry(npc.id).or_insert_with(|| Pose::of(npc));
        let angle = Some(pose.position.angle_to(&there)).filter(|angle| *angle >= SMALLEST_TURN);
        let turn = angle.unwrap_or(0.0) / TURNING_SPEED;
        let takes = (left + turn).min(LONGEST_TURN);
        pose.position = pose.position.facing(&there);
        pose.turns_until = at + takes;
        if let Some(Some(until)) = self.talking.get_mut(&npc.id) {
            *until += takes;
        }
        if is_vendor {
            self.turn_back_after(npc, at + takes);
        }
        takes
    }

    /// Have a vendor turn back a while after this time, which is when it did something for a
    /// customer.
    pub(super) fn turn_back_after(&mut self, npc: &Arc<Npc>, at: f64) {
        let (least, spread) = LINGERS;
        let at = at + least + spread * roll();
        self.attentive.0.insert(npc.id, (npc.clone(), at));
    }

    /// Vendors who are done with their customers look again where they did at first.
    pub(super) fn turn_vendors_back(&mut self, now: f64) {
        let attentive = &mut self.attentive.0;
        let done = attentive.extract_if(.., |_, (_, at)| is_due(*at, now));
        let done: Vec<Arc<Npc>> = done.map(|(_, (npc, _))| npc).collect();
        for npc in done {
            if let Some(pose) = self.poses.0.get_mut(&npc.id) {
                pose.position = npc.position;
            }
            let turned = Fight::Turned {
                monster: npc.id,
                state: self.npc_moves(&npc, None),
                degrees: npc.position.degrees() as f32,
            };
            self.show_fight(&npc.position, None, &turned);
        }
    }

    fn is_talking(&self, now: f64, npc: u32) -> bool {
        match self.talking.get(&npc) {
            None => false,
            Some(None) => true,
            // If the clock went back a lot, it doesn't count anymore.
            Some(Some(until)) => {
                let left = until - now;
                left > 0.0 && left <= MAX_DURATION + LONGEST_TURN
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

    /// Have an NPC turn to the player, which began at this time. Returns how many seconds it takes.
    pub(crate) fn turn_npc(&self, at: f64, npc: &Arc<Npc>) -> f64 {
        let state = self.world();
        state.map_or(0.0, |mut state| state.turn_npc(at, npc, self.character))
    }

    /// Everyone near sees an NPC make this gesture. Vendors don't while they cast something.
    pub(crate) fn show_npc_gesture(&self, npc: &Npc, command: Command) {
        let state = self.world();
        let Some(mut state) = state.filter(|state| !state.is_serving(npc.id)) else {
            return;
        };
        let gesture = Fight::Gesture {
            monster: npc.id,
            state: state.npc_moves(npc, None),
            command,
        };
        state.show_fight(&npc.position, None, &gesture);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::npcs::{NpcRecord, temporary};
    use crate::store::Played;

    /// An NPC with as much to say as possible is busy for all of that, and while it turns.
    #[test]
    fn an_npc_that_turns_talks_for_longer_than_its_script() {
        let world = Arc::new(World::new());
        let stats = CharacterStats::new();
        let fellow = Fellow::new(1, "Ari", &stats);
        let setup = CharacterSetup::default();
        let account = "ari".to_string();
        let player = world.enter(0.0, fellow, setup, account, stats, Played::default());
        let [x, y, z] = Position::HOLTBURG.origin;
        let [npc, ..] = temporary();
        // It looks to the north, and the player stands to the south.
        let npc = NpcRecord {
            cell: Position::HOLTBURG.cell,
            x,
            y: y + 2.0,
            z,
            qw: 1.0,
            qz: 0.0,
            ..npc
        };
        let npc = Arc::new(npc.npc().unwrap());
        player.start_talk(0.0, npc.id).unwrap().until(MAX_DURATION);
        let turn = player.turn_npc(0.0, &npc);
        assert!(turn > 2.0, "{turn}");
        for now in [0.0, 1.0, turn + 0.1, MAX_DURATION + turn - 0.1] {
            assert!(player.is_talking(now, npc.id), "{now}");
        }
        assert!(!player.is_talking(MAX_DURATION + turn, npc.id));
        // Not if the clock was set back a lot
        assert!(!player.is_talking(-10.0, npc.id));
    }
}
