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
use crate::npc_emotes::{MAX_DURATION, QUESTION_SECONDS, Unusable, Welcome, reactions};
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
/// If an NPC has more than this left to say, in seconds, the clock was set back, and it's free. Any
/// limit frees it early after some such changes, but without one, it could be busy for as long as
/// the clock went back. This is about 1212, which no talk reaches otherwise: a script has at most 20
/// steps with pauses of up to 60 seconds, so 1200, and can end with a question, which adds 10. A
/// turn only adds to that once it begins, when the pause before it is over: that leaves 19 pauses,
/// the turn and the question, so 1152. Each turn only begins after the one before, so there's never
/// more than one left.
pub(crate) const LONGEST_TALK: f64 = MAX_DURATION + LONGEST_TURN + QUESTION_SECONDS;

/// Who an NPC talks to.
pub(super) struct Attended {
    character: u32,
    /// When it's free again. `None` while what the player gets is stored.
    until: Option<f64>,
}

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
    /// Where it was put, but facing the way that it does now, or will once it has turned.
    position: Position,
    /// How often it moved, and how often clients were told where it is.
    motions: u16,
    positions: u16,
    /// When it began to turn there, when it looks there, and whether it turns to the right.
    turns_since: f64,
    turns_until: f64,
    turns_right: bool,
}

impl Pose {
    fn of(npc: &Npc) -> Self {
        Self {
            position: npc.position,
            motions: 0,
            positions: 0,
            turns_since: 0.0,
            turns_until: 0.0,
            turns_right: false,
        }
    }

    /// How many seconds it still takes until it looks where it turns to.
    fn turns_for(&self, now: f64) -> f64 {
        // If the clock was set back to before that, the turn is over.
        if (self.turns_since..self.turns_until).contains(&now) {
            self.turns_until - now
        } else {
            0.0
        }
    }

    /// Have it turn at this time, from one way to another. Returns how many seconds that takes.
    fn turn(&mut self, at: f64, from: Position, to: Position) -> f64 {
        let right = (to.degrees() - from.degrees()).rem_euclid(360.0);
        self.turns_right = right <= 180.0;
        let angle = right.min(360.0 - right).to_radians();
        let takes = if angle < SMALLEST_TURN {
            0.0
        } else {
            angle / TURNING_SPEED
        };
        self.position = to;
        self.turns_since = at;
        self.turns_until = at + takes;
        takes
    }

    /// Where it is, and which way it looks at this time.
    fn facing_at(&self, at: f64) -> Position {
        let left = (self.turns_for(at) * TURNING_SPEED).to_degrees();
        self.position
            .turned(if self.turns_right { -left } else { left })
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

/// A vendor who looks at a customer.
#[derive(Debug)]
struct Attention {
    vendor: Arc<Npc>,
    /// When it last did something for one.
    since: f64,
    turns_back: f64,
}

/// The vendors who look at a customer, by their IDs.
#[derive(Debug, Default)]
pub(super) struct Attentive(BTreeMap<u32, Attention>);

impl Attentive {
    /// Something else will tell when it does.
    pub(super) fn forget(&mut self, vendor: u32) {
        self.0.remove(&vendor);
    }

    #[cfg(test)]
    pub(super) fn turns_back(&self, vendor: u32) -> Option<f64> {
        self.0.get(&vendor).map(|it| it.turns_back)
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
            let classes = shops.flat_map(|shop| shop.goods.iter().chain([&shop.currency]));
            // 0 is pyreals there.
            let mut classes: Vec<u32> = classes.copied().filter(|class| *class != 0).collect();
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
                        Ok((shop, unknown)) => {
                            npc.shop = Some(shop);
                            if !unknown.is_empty() {
                                problems.push(format!("UNKNOWN_GOODS of 0x{id:08X}: {unknown:?}"));
                            }
                        }
                        Err(why) => {
                            problems.push(format!("UNUSABLE_SHOP of 0x{id:08X}: {why}"));
                        }
                    }
                }
                let mut lost_welcome = None;
                if npc.shop.is_some() {
                    let category = EmoteCategory::VendorEmoteCategory as u32;
                    let welcome = emotes.extract_if(.., |emote| emote.category == category);
                    match Welcome::new(&welcome.collect::<Vec<_>>()) {
                        Ok(welcome) => npc.welcome = welcome,
                        Err(row) => {
                            lost_welcome = Some(Unusable {
                                set: (category, 0, String::new()),
                                row: Some(row),
                            });
                        }
                    }
                }
                let mut all = reactions(emotes, &definitions, contracts);
                all.unusable.extend(lost_welcome);
                if npc.shop.is_none() {
                    npc.wants = all.wants;
                    npc.examines = all.examines;
                    npc.used = all.used;
                } else {
                    let give = EmoteCategory::GiveEmoteCategory as u32;
                    let used = EmoteCategory::UseEmoteCategory as u32;
                    let refuse = EmoteCategory::RefuseEmoteCategory as u32;
                    let wants = all.wants.iter().map(|wanted| (give, wanted.item));
                    let examines = all.examines.iter().map(|it| (refuse, it.item));
                    let sets = wants.chain(examines).chain(all.used.map(|_| (used, 0)));
                    let sets = sets.map(|(category, item)| Unusable {
                        set: (category, item, String::new()),
                        row: None,
                    });
                    all.unusable.extend(sets);
                }
                for what in all.unusable {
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

    /// Have an NPC start with another motion, facing someone at `there` if that's given. In the
    /// client, that ends a turn that still goes on.
    pub(super) fn npc_moves(&mut self, npc: &Npc, there: Option<&Position>) -> Snapshot {
        let pose = self.poses.0.entry(npc.id).or_insert_with(|| Pose::of(npc));
        if let Some(there) = there {
            pose.position = pose.position.facing(there);
        }
        pose.turns_until = 0.0;
        pose.motions = pose.motions.wrapping_add(1);
        pose.positions = pose.positions.wrapping_add(1);
        self.poses.state_of(npc)
    }

    /// Have an NPC turn at this time, to look like this. Returns how it stands when it begins, which
    /// is where clients turn it from, and how many seconds it takes.
    pub(super) fn npc_turns(&mut self, at: f64, npc: &Npc, to: Position) -> (Snapshot, f64) {
        let pose = self.poses.0.entry(npc.id).or_insert_with(|| Pose::of(npc));
        let from = pose.facing_at(at);
        pose.position = from;
        let state = self.npc_moves(npc, None);
        let pose = self.poses.0.get_mut(&npc.id);
        (state, pose.map_or(0.0, |pose| pose.turn(at, from, to)))
    }

    /// How many seconds it still takes until this NPC looks where it turns to.
    pub(super) fn turns_for(&self, npc: u32, now: f64) -> f64 {
        self.poses
            .0
            .get(&npc)
            .map_or(0.0, |pose| pose.turns_for(now))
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
        let to = self.state_of_npc(npc).position.facing(&there);
        let (state, takes) = self.npc_turns(at, npc, to);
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
        let talk = self.talking.get_mut(&npc.id);
        if let Some(until) = talk.and_then(|talk| talk.until.as_mut()) {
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
        let attention = Attention {
            vendor: npc.clone(),
            since: at,
            turns_back: at + least + spread * roll(),
        };
        self.attentive.0.insert(npc.id, attention);
    }

    /// A vendor just did something for a player besides turning to them. If it looks at a customer, or
    /// does a service for one, it turns back a while after this. In the captures, there were seven
    /// times when the last gesture before it turned back had no turn of its own. It turned back 2.06
    /// to 3.18 seconds after that gesture six times, and once after 17.
    fn vendor_acts(&mut self, now: f64, vendor: u32) {
        self.speaks_during_service(vendor, now);
        let attention = self.attentive.0.get(&vendor);
        if let Some(attention) = attention.filter(|it| it.since < now) {
            let npc = attention.vendor.clone();
            self.turn_back_after(&npc, now);
        }
    }

    /// Vendors who are done with their customers look again where they did at first.
    pub(super) fn turn_vendors_back(&mut self, now: f64) {
        let attentive = &mut self.attentive.0;
        let done = attentive.extract_if(.., |_, it| is_due(it.turns_back, now));
        let done: Vec<Arc<Npc>> = done.map(|(_, it)| it.vendor).collect();
        for npc in done {
            let (state, _) = self.npc_turns(now, &npc, npc.position);
            let turned = Fight::Turned {
                monster: npc.id,
                state,
                degrees: npc.position.degrees() as f32,
            };
            self.show_fight(&npc.position, None, &turned);
        }
    }

    fn is_talking(&self, now: f64, npc: u32) -> bool {
        let Some(talk) = self.talking.get(&npc) else {
            return false;
        };
        match talk.until {
            None => true,
            // If the clock went back a lot, it doesn't count anymore.
            Some(until) => {
                let left = until - now;
                left > 0.0 && left <= LONGEST_TALK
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
    character: u32,
    is_known: bool,
}

impl Talking {
    /// What the player gets is stored, and the NPC talks until then.
    pub(crate) fn until(mut self, end: f64) {
        let talk = Attended {
            character: self.character,
            until: Some(end),
        };
        self.world.lock().talking.insert(self.npc, talk);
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

    /// One of what a vendor in sight of someone at `here` sells, by the good's ID, also if a player
    /// sold it.
    pub(super) fn good_in_sight(&self, state: &State, here: &Position, id: u32) -> Option<Stack> {
        let vendors = self.seen_npcs.keys();
        let mut vendors = vendors.filter_map(|vendor| self.npc_in_sight(here, *vendor));
        vendors.find_map(|vendor| {
            let mut goods = vendor.shop.as_ref()?.goods.iter();
            let Some(good) = goods.find(|good| good.id == id) else {
                return state.stocks.ware(vendor.id, id);
            };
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

    /// A vendor speaks to a player.
    pub(crate) fn vendor_speaks(&self, now: f64, vendor: u32) {
        if let Some(mut state) = self.world() {
            state.vendor_acts(now, vendor);
        }
    }

    /// Everyone near sees an NPC make this gesture. Vendors don't while they do a service or still
    /// turn, for whomever: in the client, that would end the turn or the cast.
    pub(crate) fn show_npc_gesture(&self, now: f64, npc: &Npc, command: Command) {
        // The time at which a talk goes on is rounded.
        const ROUNDING: f64 = 0.001;
        let state = self.world().filter(|state| {
            let still_turns = state.turns_for(npc.id, now) > ROUNDING;
            !still_turns && !state.is_serving(npc.id)
        });
        let Some(mut state) = state else {
            return;
        };
        let gesture = Fight::Gesture {
            monster: npc.id,
            state: state.npc_moves(npc, None),
            command,
        };
        state.show_fight(&npc.position, None, &gesture);
        state.vendor_acts(now, npc.id);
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
        Some(self.attend(&mut state, npc))
    }

    /// The same for an NPC that waited for an answer of this player. Returns `None` if it talks to
    /// someone else by now.
    pub(crate) fn go_on_with(&self, now: f64, npc: u32) -> Option<Talking> {
        let mut state = self.world()?;
        let talk = state.talking.get(&npc);
        let waits = talk.is_some_and(|it| it.character == self.character && it.until.is_some());
        if !waits && state.is_talking(now, npc) {
            return None;
        }
        Some(self.attend(&mut state, npc))
    }

    fn attend(&self, state: &mut State, npc: u32) -> Talking {
        let talk = Attended {
            character: self.character,
            until: None,
        };
        state.talking.insert(npc, talk);
        Talking {
            world: self.world.clone(),
            npc,
            character: self.character,
            is_known: false,
        }
    }

    /// An NPC that talks to this player has nothing left to do but to wait for an answer, until
    /// then.
    pub(crate) fn wait_for_answer(&self, npc: u32, until: f64) {
        let Some(mut state) = self.world() else {
            return;
        };
        let talk = state.talking.get_mut(&npc);
        if let Some(talk) = talk.filter(|it| it.character == self.character) {
            talk.until = Some(until);
        }
    }

    /// The NPC with this ID, if the player sees it.
    pub(crate) fn sees_npc(&self, id: u32) -> Option<Arc<Npc>> {
        let state = self.world()?;
        let here = *state.sessions.get(&self.character)?.body.position();
        self.npc_in_sight(&here, id)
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
    use asheron_rs::enums::ItemType;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::npcs::{NpcRecord, temporary};
    use crate::spells::SpellRecord;
    use crate::store::Played;
    use crate::vendors::Shop;

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let account = id.to_string();
        let mut player = world.enter(0.0, fellow, setup, account, stats, Played::default());
        player.finish_loading(0.0);
        player.look(0.0);
        player
    }

    /// Someone who sells things, looks to the north, and stands 2 meters to the north of where
    /// players arrive.
    fn vendor() -> Arc<Npc> {
        let [x, y, z] = Position::HOLTBURG.origin;
        let [vendor, ..] = temporary();
        let vendor = NpcRecord {
            cell: Position::HOLTBURG.cell,
            x,
            y: y + 2.0,
            z,
            qw: 1.0,
            qz: 0.0,
            ..vendor
        };
        let mut vendor = vendor.npc().unwrap();
        vendor.shop = Some(Shop {
            kinds: ItemType::FOOD,
            min_value: 0,
            max_value: 100,
            buy_rate: 1.0,
            sell_rate: 1.0,
            currency: None,
            goods: Vec::new(),
        });
        Arc::new(vendor)
    }

    /// Whether it still turns to a customer or back, it goes on from where it looks by then.
    #[test]
    fn an_npc_that_still_turns_goes_on_from_there() {
        let halfway = LONGEST_TURN;
        for turns_back in [false, true] {
            for is_north in [false, true] {
                for orders in [false, true] {
                    let world = Arc::new(World::new());
                    let vendor = vendor();
                    let (south, other) = (enter(&world, 1), enter(&world, 2));
                    if is_north {
                        let [x, y, z] = Position::HOLTBURG.origin;
                        let there = Position {
                            origin: [x, y + 4.0, z],
                            ..Position::HOLTBURG
                        };
                        let mut state = world.lock();
                        state
                            .sessions
                            .get_mut(&2)
                            .unwrap()
                            .body
                            .teleport(0.0, there);
                    }
                    let takes = south.turn_npc(0.0, &vendor);
                    assert!((takes - halfway).abs() < 0.001, "{takes}");
                    let mut now = 1.0;
                    if turns_back {
                        let back = world.lock().attentive.turns_back(vendor.id).unwrap();
                        world.expire(back);
                        now += back;
                    }
                    let left = if orders {
                        let customer = other.customer().unwrap();
                        let spells = vec![SpellRecord::default()];
                        other.order_services(now, &vendor, customer, spells);
                        world.lock().turns_for(vendor.id, now)
                    } else {
                        other.turn_npc(now, &vendor)
                    };
                    let expected = if is_north == turns_back {
                        halfway - 1.0
                    } else {
                        1.0
                    };
                    let case = format!("{turns_back} {is_north} {orders}: {left}");
                    assert!((left - expected).abs() < 0.001, "{case}");
                    if orders {
                        let casts = other.next_service(now).unwrap();
                        assert!((casts - expected).abs() < 0.001, "{case}: {casts}");
                    }
                }
            }
        }
    }

    /// A turn that's over stays over if the clock is set back to before it began. If it's set back to
    /// a time during the turn, there's never more left than there was then.
    #[test]
    fn a_clock_that_is_set_back_does_not_make_up_a_turn() {
        let there = Position::HOLTBURG.heading_to(0.0);
        let mut pose = Pose {
            position: there,
            motions: 0,
            positions: 0,
            turns_since: 0.0,
            turns_until: 0.0,
            turns_right: false,
        };
        // It takes no time.
        pose.turn(100.0, there, there);
        assert_eq!(
            [99.5, 100.0, 100.5].map(|now| pose.turns_for(now)),
            [0.0; 3]
        );
        assert_eq!(pose.facing_at(99.5).degrees(), 0.0);
        // It takes about a second.
        let to = there.heading_to(86.0);
        let takes = pose.turn(100.0, there, to);
        assert!((takes - 1.0).abs() < 0.01, "{takes}");
        for (now, degrees) in [
            (99.5, 86.0),
            (100.0, 0.0),
            (100.0 + takes / 2.0, 43.0),
            (102.0, 86.0),
        ] {
            let looks = pose.facing_at(now).degrees();
            let apart = (looks - degrees).rem_euclid(360.0);
            assert!(apart.min(360.0 - apart) < 0.01, "{now}: {looks}");
        }
    }

    /// Either way, it takes the shorter one.
    #[test]
    fn a_turn_goes_the_shorter_way() {
        let north = Position::HOLTBURG.heading_to(0.0);
        for (from, to, halfway) in [
            (0.0, 90.0, 45.0),
            (0.0, 270.0, 315.0),
            (350.0, 80.0, 35.0),
            (80.0, 350.0, 35.0),
        ] {
            let mut pose = Pose {
                position: north,
                motions: 0,
                positions: 0,
                turns_since: 0.0,
                turns_until: 0.0,
                turns_right: false,
            };
            let takes = pose.turn(100.0, north.heading_to(from), north.heading_to(to));
            let quarter = std::f64::consts::FRAC_PI_2 / TURNING_SPEED;
            assert!((takes - quarter).abs() < 0.001, "{from} {to}: {takes}");
            for (now, degrees) in [
                (100.0, f64::from(from)),
                (100.0 + takes / 2.0, halfway),
                (100.0 + takes, f64::from(to)),
            ] {
                let looks = pose.facing_at(now).degrees();
                let apart = (looks - degrees).rem_euclid(360.0);
                assert!(
                    apart.min(360.0 - apart) < 0.01,
                    "{from} {to} {now}: {looks}"
                );
            }
        }
    }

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
        // The script ends with a question.
        let script = MAX_DURATION + QUESTION_SECONDS;
        player.start_talk(0.0, npc.id).unwrap().until(script);
        let turn = player.turn_npc(0.0, &npc);
        assert!(turn > 2.0, "{turn}");
        for now in [0.0, 1.0, turn + 0.1, script + turn - 0.1] {
            assert!(player.is_talking(now, npc.id), "{now}");
        }
        assert!(!player.is_talking(script + turn, npc.id));
        // Another turn only begins after that one, so there's never more than one left.
        let there = Position {
            origin: [x, y + 4.0, z],
            ..Position::HOLTBURG
        };
        let mut state = world.lock();
        let session = state.sessions.get_mut(&1).unwrap();
        session.body.teleport(turn, there);
        drop(state);
        let second = player.turn_npc(turn, &npc);
        assert!(second > 2.0, "{second}");
        for now in [turn + 0.001, script + turn + second - 0.1] {
            assert!(player.is_talking(now, npc.id), "{now}");
        }
        // Not if the clock was set back a lot
        assert!(!player.is_talking(-10.0, npc.id));
    }
}
