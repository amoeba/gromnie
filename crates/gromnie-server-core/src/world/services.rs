//! What vendors do for players who pay for a service: they cast a spell on them.
//!
//! The vendor turns to the player and holds out its arms, the spell works a moment later, and the
//! vendor stands again. If more was paid for, by whomever, it comes one after the other. In the
//! captures of January 2017, 742 services were sold. ACE refuses them while the vendor is busy, and
//! casts all that someone buys together at the same time.
//!
//! TODO: 17 of those in the captures never came. In all that were looked at, the player bought
//! something else while the vendor was still turning or casting.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use super::fights::{Fight, is_due, since};
use super::foes::SMALLEST_TURN;
use super::{Presence, State};
use crate::movement::Forward;
use crate::npcs::Npc;
use crate::spells::SpellRecord;

/// How many seconds after the vendor held out its arms the spell works. This is about the median
/// of the archmage who sold dispels. For all vendors, it was 0.66.
const LANDS: f64 = 0.57;
/// How long the vendor stands before it goes on with the next one. That's the median, too.
const PAUSE: f64 = 0.87;
/// How long the vendor waits for the player's connection to store what the spell did.
const PATIENCE: f64 = 5.0;

/// A spell that a player paid for.
#[derive(Clone, Debug)]
struct Order {
    buyer: u32,
    /// The `customer` of the buyer's session then. If they die or log off, the order is lost. It
    /// stays until the vendor is done with it, as it may have turned to them already.
    customer: u64,
    spell: SpellRecord,
}

/// What the vendor does about the first order.
#[derive(Clone, Copy, Debug)]
enum Stage {
    /// It turns to the player until then.
    Turning(f64),
    /// The spell works then.
    Casting(f64),
    /// The spell worked at the first time. The connection of the session with this `customer` stores
    /// that, but the vendor goes on at the second one in any case, and at once if they die or leave.
    Landed(f64, f64, u64),
    /// It's done with that order, and stands since the first time. It takes the next one at the
    /// second one.
    Resting(f64, f64),
}

#[derive(Debug)]
struct Server {
    npc: Arc<Npc>,
    orders: VecDeque<Order>,
    stage: Stage,
    /// When it last spoke to someone since it began, if it did.
    spoke: Option<f64>,
}

/// The vendors who have something to do, by their IDs.
#[derive(Debug, Default)]
pub(super) struct Services(BTreeMap<u32, Server>);

/// A spell of a vendor that reached a player. The player's connection has to store what it does.
#[derive(Clone, Debug)]
pub(crate) struct Service {
    vendor: u32,
    /// As in the order
    customer: u64,
    /// When it landed, which tells it from the vendor's other spells.
    at: f64,
    /// Not before then, if it couldn't be stored.
    waits_until: f64,
    /// The name of the vendor
    pub(crate) by: String,
    pub(crate) spell: SpellRecord,
}

impl State {
    /// Whether this vendor has something to do for someone who paid.
    pub(super) fn is_serving(&self, vendor: u32) -> bool {
        self.services.0.contains_key(&vendor)
    }

    /// If this vendor does a service, it just spoke to someone, whoever that is.
    pub(super) fn speaks_during_service(&mut self, vendor: u32, now: f64) {
        if let Some(server) = self.services.0.get_mut(&vendor) {
            server.spoke = Some(now);
        }
    }

    /// Do what's due for all vendors.
    pub(super) fn go_on_with_services(&mut self, now: f64) {
        let busy: Vec<u32> = self.services.0.keys().copied().collect();
        for vendor in busy {
            self.go_on_with_vendor(vendor, now);
        }
    }

    fn go_on_with_vendor(&mut self, vendor: u32, now: f64) {
        // Each step makes the next one due later, so this ends.
        while let Some(server) = self.services.0.get(&vendor) {
            match server.stage {
                Stage::Turning(until) if is_due(until, now) => {
                    self.cast_service(vendor, since(until, now));
                }
                Stage::Casting(lands) if is_due(lands, now) => {
                    self.land_service(vendor, since(lands, now), now);
                }
                Stage::Landed(_, until, customer) if is_due(until, now) => {
                    let mut sessions = self.sessions.values_mut();
                    if let Some(session) = sessions.find(|it| it.customer == customer) {
                        session.is_slow = true;
                    }
                    self.end_service(vendor, now);
                }
                Stage::Resting(stood, until) if is_due(until, now) => {
                    self.next_service(vendor, stood, since(until, now));
                }
                _ => return,
            }
        }
    }

    /// Whether a spell of this NPC reaches whoever paid for it.
    fn is_served_by(&self, npc: &Npc, order: &Order) -> bool {
        self.sessions.get(&order.buyer).is_some_and(|session| {
            session.customer == order.customer
                && session.leaves_at.is_none()
                && !session.is_falling()
                && session.body.position().can_see(&npc.position, true)
        })
    }

    /// Begin with the first order of someone who's still there. The vendor stands since `stood`.
    fn next_service(&mut self, vendor: u32, stood: f64, at: f64) {
        let Some(mut server) = self.services.0.remove(&vendor) else {
            return;
        };
        while let Some(order) = server.orders.front() {
            if self.is_served_by(&server.npc, order) {
                break;
            }
            server.orders.pop_front();
        }
        let first = server.orders.front().map(|order| order.buyer);
        let there = first.and_then(|buyer| self.sessions.get(&buyer));
        let npc = server.npc.clone();
        let Some((target, there)) = first.zip(there.map(|it| *it.body.position())) else {
            let last = server.spoke.map_or(stood, |spoke| spoke.max(stood));
            self.turn_back_after(&npc, last);
            return;
        };
        // It can look there already, or be on its way.
        let looks = self.state_of_npc(&npc).position;
        let takes = if looks.angle_to(&there) < SMALLEST_TURN {
            self.turns_for(vendor, at)
        } else {
            let (state, takes) = self.npc_turns(at, &npc, looks.facing(&there));
            let by = vendor;
            self.show_fight(&npc.position, None, &Fight::Turn { by, state, target });
            takes
        };
        server.stage = Stage::Turning(at + takes);
        self.services.0.insert(vendor, server);
    }

    fn cast_service(&mut self, vendor: u32, at: f64) {
        let Some(server) = self.services.0.get(&vendor) else {
            return;
        };
        // They can have died or left while it turned.
        let first = server.orders.front();
        if !first.is_some_and(|order| self.is_served_by(&server.npc, order)) {
            return self.next_service(vendor, at, at);
        }
        let Some(server) = self.services.0.get_mut(&vendor) else {
            return;
        };
        server.stage = Stage::Casting(at + LANDS);
        let npc = server.npc.clone();
        let buyer = server.orders.front().map(|order| order.buyer);
        let there = buyer.and_then(|buyer| self.sessions.get(&buyer));
        let there = there.map(|session| *session.body.position());
        let mut state = self.npc_moves(&npc, there.as_ref());
        state.motion.forward = Some(Forward::Cast);
        let casts = Fight::Casts {
            monster: vendor,
            state,
        };
        self.show_fight(&npc.position, None, &casts);
    }

    /// The spell works, unless the player died or left.
    fn land_service(&mut self, vendor: u32, at: f64, now: f64) {
        let Some(server) = self.services.0.get_mut(&vendor) else {
            return;
        };
        let npc = server.npc.clone();
        let order = server.orders.pop_front();
        let order = order.filter(|order| self.is_served_by(&npc, order));
        let session = order.and_then(|order| Some((self.sessions.get_mut(&order.buyer)?, order)));
        let Some((session, order)) = session else {
            return self.end_service(vendor, now);
        };
        // If earlier ones have to wait, the connection won't get to this one soon either.
        let first = session.services.first();
        let is_soon = !session.is_slow && first.is_none_or(|it| is_due(it.waits_until, now));
        let customer = session.customer;
        let service = Service {
            vendor,
            customer,
            at,
            waits_until: at,
            by: npc.name.clone(),
            spell: order.spell,
        };
        // Another vendor's can have landed later, if both were due at once.
        let place = session.services.partition_point(|it| it.at <= at);
        session.services.insert(place, service);
        match self.services.0.get_mut(&vendor) {
            Some(server) if is_soon => server.stage = Stage::Landed(at, now + PATIENCE, customer),
            _ => self.end_service(vendor, now),
        }
    }

    /// The spell worked, so the vendor stands again from now on.
    fn end_service(&mut self, vendor: u32, now: f64) {
        let Some(server) = self.services.0.get_mut(&vendor) else {
            return;
        };
        server.stage = Stage::Resting(now, now + PAUSE);
        let npc = server.npc.clone();
        let stands = Fight::Roused {
            monster: vendor,
            state: self.npc_moves(&npc, None),
        };
        self.show_fight(&npc.position, None, &stands);
    }
}

impl State {
    /// Whoever dies, logs off or loses the connection doesn't get what they paid for before, not even
    /// once they're back.
    pub(super) fn lose_services(&mut self, now: f64, player: u32) {
        let Some(session) = self.sessions.get_mut(&player) else {
            return;
        };
        self.last_token += 1;
        let lost = std::mem::replace(&mut session.customer, self.last_token);
        session.services.clear();
        // Their connection may have one already, but the vendors go on now.
        let waits = |server: &Server| matches!(server.stage, Stage::Landed(.., by) if by == lost);
        let servers = self.services.0.iter().filter(|(_, it)| waits(it));
        let waiting: Vec<u32> = servers.map(|(vendor, _)| *vendor).collect();
        for vendor in waiting {
            self.end_service(vendor, now);
        }
    }

    /// The vendor can go on after this one, if it didn't do that already.
    fn finish_service(&mut self, now: f64, service: &Service) {
        let server = self.services.0.get(&service.vendor);
        if let Some(Stage::Landed(at, ..)) = server.map(|it| it.stage)
            && at == service.at
        {
            self.end_service(service.vendor, now);
        }
    }
}

impl Presence {
    /// Tells what the player buys now from what they buy after they died or logged off.
    pub(crate) fn customer(&self) -> Option<u64> {
        let state = self.world()?;
        Some(state.sessions.get(&self.character)?.customer)
    }

    /// The player paid this vendor for these spells. They were this [`customer`](Self::customer)
    /// when they began to. If they died since, they get nothing.
    pub(crate) fn order_services(
        &self,
        now: f64,
        npc: &Arc<Npc>,
        customer: u64,
        spells: Vec<SpellRecord>,
    ) {
        if spells.is_empty() {
            return;
        }
        let Some(mut state) = self.world() else {
            return;
        };
        let session = state.sessions.get(&self.character);
        if !session.is_some_and(|session| session.customer == customer) {
            return;
        }
        // So that it isn't too late for what was due before.
        state.go_on_with_vendor(npc.id, now);
        state.attentive.forget(npc.id);
        let server = state.services.0.entry(npc.id).or_insert_with(|| Server {
            npc: npc.clone(),
            orders: VecDeque::new(),
            stage: Stage::Resting(now, now),
            spoke: None,
        });
        let orders = spells.into_iter().map(|spell| Order {
            buyer: self.character,
            customer,
            spell,
        });
        server.orders.extend(orders);
        state.go_on_with_vendor(npc.id, now);
    }

    /// How many seconds it is until the next step of a vendor whom the player paid for something
    /// that's still to come, so that it isn't late, or until a spell that landed can be stored.
    pub(crate) fn next_service(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let landed = session.services.first();
        let servers = state.services.0.values();
        let is_mine = |order: &Order| order.customer == session.customer;
        let steps = servers.filter(|server| server.orders.iter().any(is_mine));
        let times = steps.filter_map(|server| match server.stage {
            Stage::Turning(at) | Stage::Casting(at) | Stage::Resting(_, at) => Some(at),
            // It waits for a connection, which tells it.
            Stage::Landed(..) => None,
        });
        let times = times.chain(landed.map(|it| it.waits_until));
        times
            .map(|at| if is_due(at, now) { 0.0 } else { at - now })
            .min_by(f64::total_cmp)
    }

    /// The spells of vendors that reached the player since the last time. If the first one has to
    /// wait, so do the others. After storing what they do, call `end_service` for each.
    pub(crate) fn take_services(&self, now: f64) -> Vec<Service> {
        let Some(mut state) = self.world() else {
            return Vec::new();
        };
        state.go_on_with_services(now);
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return Vec::new();
        };
        session.is_slow = false;
        let first = session.services.first();
        if !first.is_some_and(|first| is_due(first.waits_until, now)) {
            return Vec::new();
        }
        std::mem::take(&mut session.services)
    }

    /// These couldn't be stored, so they wait until then, and so do all that come after them. Not
    /// if the player died or logged off meanwhile, even if they're back. The vendors go on.
    pub(crate) fn keep_services(&self, now: f64, until: f64, mut services: Vec<Service>) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        session.is_slow = false;
        for service in &mut services {
            service.waits_until = until;
        }
        let is_kept = |it: &Service| it.customer == session.customer;
        if services.iter().all(is_kept) {
            // Those that landed while the store still worked on these
            services.append(&mut session.services);
            session.services.clone_from(&services);
        }
        for service in &services {
            state.finish_service(now, service);
        }
    }

    /// The player knows what the spell did, so the vendor can go on. If it did that already, this
    /// does nothing.
    pub(crate) fn end_service(&self, now: f64, service: &Service) {
        if let Some(mut state) = self.world() {
            if let Some(session) = state.sessions.get_mut(&self.character) {
                session.is_slow = false;
            }
            state.finish_service(now, service);
        }
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::DamageType;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::movement::Position;
    use crate::npcs::{NpcRecord, temporary};
    use crate::store::Played;
    use crate::world::player_deaths::{Blow, Life};
    use crate::world::{Session, World};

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

    fn order(player: &Presence, now: f64, vendor: &Arc<Npc>, spells: Vec<SpellRecord>) {
        let customer = player.customer().unwrap();
        player.order_services(now, vendor, customer, spells);
    }

    /// A vendor right where players arrive.
    fn vendor() -> Arc<Npc> {
        let [vendor, ..] = temporary();
        let [x, y, z] = Position::HOLTBURG.origin;
        let vendor = NpcRecord {
            cell: Position::HOLTBURG.cell,
            x,
            y,
            z,
            ..vendor
        };
        Arc::new(vendor.npc().unwrap())
    }

    fn stage(world: &World, vendor: &Npc) -> Option<Stage> {
        let state = world.lock();
        state.services.0.get(&vendor.id).map(|it| it.stage)
    }

    /// Let time pass until the vendor is that far. Returns when that is.
    fn wait_for(world: &World, vendor: &Npc, from: f64, is_there: fn(&Stage) -> bool) -> f64 {
        let mut now = from;
        while !stage(world, vendor).as_ref().is_some_and(is_there) {
            now += 0.05;
            assert!(now < from + 20.0, "{:?}", stage(world, vendor));
            world.expire(now);
        }
        now
    }

    #[test]
    fn a_spell_only_reaches_players_who_are_alive_and_in_sight() {
        type Change = fn(&mut Session, f64);
        let changes: [(Change, usize); 3] = [
            (|_, _| {}, 1),
            (|session, now| session.life = Life::Falling(now + 1.1), 0),
            (
                |session, now| {
                    let elsewhere = Position {
                        cell: 0x0107_0102,
                        ..Position::HOLTBURG
                    };
                    session.body.teleport(now, elsewhere);
                },
                0,
            ),
        ];
        for (i, (change, expected)) in changes.into_iter().enumerate() {
            let world = Arc::new(World::new());
            let vendor = vendor();
            let player = enter(&world, 1);
            order(&player, 0.0, &vendor, vec![SpellRecord::default()]);
            let casts = |stage: &Stage| matches!(stage, Stage::Casting(_));
            let now = wait_for(&world, &vendor, 0.0, casts);
            change(world.lock().sessions.get_mut(&1).unwrap(), now);
            world.expire(now + LANDS);
            let landed = world.lock().sessions[&1].services.len();
            assert_eq!(landed, expected, "change {i}");
            // The vendor goes on at once if there's nothing to store.
            let rests = matches!(stage(&world, &vendor), Some(Stage::Resting(..)));
            assert_eq!(rests, expected == 0, "change {i}");
        }
    }

    /// The vendor waits for the connection of the player whose spell landed last.
    #[test]
    fn a_connection_that_comes_late_does_not_end_the_service_of_someone_else() {
        let world = Arc::new(World::new());
        let vendor = vendor();
        let (first, second) = (enter(&world, 1), enter(&world, 2));
        order(&first, 0.0, &vendor, vec![SpellRecord::default()]);
        order(&second, 0.0, &vendor, vec![SpellRecord::default()]);
        let landed = |stage: &Stage| matches!(stage, Stage::Landed(..));
        let rests = |stage: &Stage| matches!(stage, Stage::Resting(..));
        let now = wait_for(&world, &vendor, 0.0, landed);
        // It gives up on the first one, and goes on.
        let now = wait_for(&world, &vendor, now, |it| matches!(it, Stage::Casting(_)));
        let now = wait_for(&world, &vendor, now, landed);
        let [late] = &first.take_services(now)[..] else {
            panic!("one service");
        };
        first.end_service(now, late);
        assert!(stage(&world, &vendor).as_ref().is_some_and(landed));
        let [own] = &second.take_services(now)[..] else {
            panic!("one service");
        };
        second.end_service(now, own);
        assert!(stage(&world, &vendor).as_ref().is_some_and(rests));
    }

    /// It turns back 2 to 4 seconds after it stood, also if the player's connection took long.
    #[test]
    fn a_vendor_turns_back_after_it_stood() {
        for late in [0.0, 0.8, 1.5, 4.0] {
            let world = Arc::new(World::new());
            let vendor = vendor();
            let player = enter(&world, 1);
            order(&player, 0.0, &vendor, vec![SpellRecord::default()]);
            let now = wait_for(&world, &vendor, 0.0, |it| matches!(it, Stage::Landed(..)));
            let [service] = &player.take_services(now)[..] else {
                panic!("one service");
            };
            let stood = now + late;
            player.end_service(stood, service);
            world.expire(stood + PAUSE);
            let back = world.lock().attentive.turns_back(vendor.id).unwrap();
            assert!(
                (2.0..=4.0).contains(&(back - stood)),
                "{late}: {back} {stood}"
            );
        }
    }

    /// Also 2 to 4 seconds after it spoke to someone else during the service, if that's later.
    #[test]
    fn a_vendor_turns_back_after_it_spoke() {
        for _ in 0..50 {
            let world = Arc::new(World::new());
            let vendor = vendor();
            let (player, other) = (enter(&world, 1), enter(&world, 2));
            order(&player, 0.0, &vendor, vec![SpellRecord::default()]);
            other.vendor_speaks(0.0, vendor.id);
            let stood = wait_for(&world, &vendor, 0.0, |it| matches!(it, Stage::Landed(..)));
            let [service] = &player.take_services(stood)[..] else {
                panic!("one service");
            };
            player.end_service(stood, service);
            let spoke = stood + 0.8;
            other.vendor_speaks(spoke, vendor.id);
            world.expire(stood + PAUSE);
            let back = world.lock().attentive.turns_back(vendor.id).unwrap();
            assert!((2.0..=4.0).contains(&(back - spoke)), "{back} {spoke}");
            // It stands by then.
            let now = spoke + 1.9;
            other.vendor_speaks(now, vendor.id);
            let back = world.lock().attentive.turns_back(vendor.id).unwrap();
            assert!((2.0..=4.0).contains(&(back - now)), "{back} {now}");
            // Nobody has its attention anymore.
            world.expire(back);
            other.vendor_speaks(back + 0.1, vendor.id);
            assert_eq!(world.lock().attentive.turns_back(vendor.id), None);
        }
    }

    /// If the player leaves while the vendor turns to them, it casts nothing, and turns to the
    /// next one right away.
    #[test]
    fn a_vendor_does_not_cast_on_someone_who_left() {
        let world = Arc::new(World::new());
        let vendor = vendor();
        let (first, second) = (enter(&world, 1), enter(&world, 2));
        for player in [&first, &second] {
            order(player, 0.0, &vendor, vec![SpellRecord::default()]);
        }
        let mut state = world.lock();
        if let Some(server) = state.services.0.get_mut(&vendor.id) {
            server.stage = Stage::Turning(1.0);
        }
        state.sessions.get_mut(&1).unwrap().life = Life::Falling(1.5);
        state.go_on_with_services(1.0);
        let server = &state.services.0[&vendor.id];
        let buyers: Vec<u32> = server.orders.iter().map(|order| order.buyer).collect();
        assert_eq!(buyers, [2]);
        drop(state);
        let now = wait_for(&world, &vendor, 1.0, |it| matches!(it, Stage::Landed(..)));
        assert_eq!(second.take_services(now).len(), 1);
        assert!(first.take_services(now).is_empty());

        // If nobody else is there, it's done.
        order(&second, now, &vendor, vec![SpellRecord::default()]);
        let mut state = world.lock();
        if let Some(server) = state.services.0.get_mut(&vendor.id) {
            server.stage = Stage::Turning(now + 1.0);
        }
        state.sessions.get_mut(&2).unwrap().life = Life::Falling(now + 1.5);
        state.go_on_with_services(now + 1.0);
        assert!(state.services.0.is_empty());
    }

    /// Also if it couldn't be stored right away.
    #[test]
    fn whoever_dies_misses_a_spell_that_is_not_stored_yet() {
        let world = Arc::new(World::new());
        let vendor = vendor();
        let player = enter(&world, 1);
        order(&player, 0.0, &vendor, vec![SpellRecord::default()]);
        let now = wait_for(&world, &vendor, 0.0, |it| matches!(it, Stage::Landed(..)));
        let blow = Blow {
            by: 9,
            name: "Tan Rat",
            kind: DamageType::SLASHING,
            is_critical: false,
        };
        let taken = player.take_services(now);
        assert_eq!(taken.len(), 1);
        player.keep_services(now, now + 5.0, taken.clone());
        assert_eq!(world.lock().sessions[&1].services.len(), 1);
        assert!(world.lock().hurt_player(now, 1, 100_000, &blow).is_fatal);
        assert!(world.lock().sessions[&1].services.is_empty());
        // The vendor goes on.
        assert!(matches!(stage(&world, &vendor), Some(Stage::Resting(..))));
        // It's too late to keep them now, also once the player is back.
        player.keep_services(now, now + 5.0, taken.clone());
        assert!(world.lock().sessions[&1].services.is_empty());
        world.lock().sessions.get_mut(&1).unwrap().life = Life::Mortal;
        player.keep_services(now, now + 5.0, taken);
        assert!(world.lock().sessions[&1].services.is_empty());
    }

    /// Both spells land before the connection sees to them. Each vendor goes on by itself.
    #[test]
    fn two_vendors_serve_a_player_at_once() {
        for is_lost in [false, true] {
            let world = Arc::new(World::new());
            let first = vendor();
            let second = Arc::new(Npc {
                id: first.id + 1,
                ..(*first).clone()
            });
            let (player, other) = (enter(&world, 1), enter(&world, 2));
            let vendors = [&first, &second];
            for vendor in vendors {
                order(&player, 0.0, vendor, vec![SpellRecord::default()]);
                order(&other, 0.0, vendor, vec![SpellRecord::default()]);
            }
            let now = wait_for(&world, &first, 0.0, |it| matches!(it, Stage::Landed(..)));
            assert_eq!(world.lock().sessions[&1].services.len(), 2);
            let rests = |vendor| matches!(stage(&world, vendor), Some(Stage::Resting(..)));
            assert_eq!(vendors.map(|it| rests(it)), [false, false]);
            if is_lost {
                player.log_off(now);
                assert!(player.take_services(now).is_empty());
            } else {
                let taken = player.take_services(now);
                let by: Vec<u32> = taken.iter().map(|it| it.vendor).collect();
                assert_eq!(by, [first.id, second.id]);
                for service in &taken {
                    player.end_service(now, service);
                }
            }
            assert_eq!(vendors.map(|it| rests(it)), [true, true]);

            // Then it's the other player's turn, with both.
            wait_for(&world, &first, now, |it| matches!(it, Stage::Landed(..)));
            assert_eq!(world.lock().sessions[&2].services.len(), 2, "{is_lost}");
            assert!(world.lock().sessions[&1].services.is_empty());
        }
    }

    /// Hosts can be late, so both can be due at once.
    #[test]
    fn spells_of_two_vendors_work_in_the_order_in_which_they_land() {
        let world = Arc::new(World::new());
        let later = vendor();
        let sooner = Arc::new(Npc {
            id: later.id + 1,
            ..(*later).clone()
        });
        let player = enter(&world, 1);
        order(&player, 0.0, &sooner, vec![SpellRecord::default()]);
        order(&player, 0.1, &later, vec![SpellRecord::default()]);
        let casts = |it: &Stage| matches!(it, Stage::Casting(_));
        let now = wait_for(&world, &later, 0.1, casts) + LANDS;
        assert!(stage(&world, &sooner).as_ref().is_some_and(casts));
        world.expire(now);
        let taken = player.take_services(now);
        let by: Vec<u32> = taken.iter().map(|it| it.vendor).collect();
        assert_eq!(by, [sooner.id, later.id]);
    }

    /// They paid, and died before the store was done with that.
    #[test]
    fn whoever_died_while_they_paid_gets_nothing() {
        let world = Arc::new(World::new());
        let vendor = vendor();
        let player = enter(&world, 1);
        let customer = player.customer().unwrap();
        world.lock().lose_services(0.0, 1);
        player.order_services(0.0, &vendor, customer, vec![SpellRecord::default()]);
        assert!(stage(&world, &vendor).is_none());
        order(&player, 0.0, &vendor, vec![SpellRecord::default()]);
        assert!(stage(&world, &vendor).is_some());
    }

    /// The character is still there for some seconds, and so is its connection.
    #[test]
    fn whoever_logs_off_misses_a_spell_that_is_not_stored_yet() {
        let world = Arc::new(World::new());
        let vendor = vendor();
        let player = enter(&world, 1);
        order(&player, 0.0, &vendor, vec![SpellRecord::default(); 2]);
        let now = wait_for(&world, &vendor, 0.0, |it| matches!(it, Stage::Landed(..)));
        let taken = player.take_services(now);
        player.keep_services(now, now + 1.0, taken);
        player.log_off(now);
        assert_eq!(player.next_service(now), None);
        assert!(player.take_services(now + 1.0).is_empty());
    }

    /// Whether the vendor was still turning to them or cast already, and whether they died or
    /// logged off. What they buy after that works.
    #[test]
    fn whoever_comes_back_does_not_get_a_spell_from_before() {
        let turns = |it: &Stage| matches!(it, Stage::Turning(_));
        let casts = |it: &Stage| matches!(it, Stage::Casting(_));
        let landed = |it: &Stage| matches!(it, Stage::Landed(..));
        let stages: [fn(&Stage) -> bool; 2] = [turns, casts];
        for (is_there, dies) in [(0, false), (0, true), (1, false), (1, true)] {
            let world = Arc::new(World::new());
            // It has to turn halfway around.
            let [x, y, z] = Position::HOLTBURG.origin;
            let vendor = Arc::new(Npc {
                position: Position {
                    origin: [x, y + 2.0, z],
                    heading: [1.0, 0.0],
                    ..Position::HOLTBURG
                },
                ..(*vendor()).clone()
            });
            let (mut player, other) = (enter(&world, 1), enter(&world, 2));
            order(&player, 0.0, &vendor, vec![SpellRecord::default(); 2]);
            order(&other, 0.0, &vendor, vec![SpellRecord::default()]);
            let now = if stages[is_there](&stage(&world, &vendor).unwrap()) {
                0.0
            } else {
                wait_for(&world, &vendor, 0.0, stages[is_there])
            };
            if dies {
                let blow = Blow {
                    by: 9,
                    name: "Tan Rat",
                    kind: DamageType::SLASHING,
                    is_critical: false,
                };
                assert!(world.lock().hurt_player(now, 1, 100_000, &blow).is_fatal);
                world.lock().sessions.get_mut(&1).unwrap().life = Life::Mortal;
            } else {
                player = enter(&world, 1);
            }
            let case = format!("{is_there} {dies}");
            assert_eq!(player.next_service(now), None, "{case}");
            let now = wait_for(&world, &vendor, now, landed);
            assert!(world.lock().sessions[&1].services.is_empty(), "{case}");
            let [own] = &other.take_services(now)[..] else {
                panic!("{case}");
            };
            other.end_service(now, own);

            order(&player, now, &vendor, vec![SpellRecord::default()]);
            let now = wait_for(&world, &vendor, now, landed);
            assert_eq!(player.take_services(now).len(), 1, "{case}");
        }
    }

    /// The second one can land while the store still works on the first one, and then fails.
    #[test]
    fn a_vendor_does_not_wait_for_a_spell_behind_one_that_waits() {
        let world = Arc::new(World::new());
        let vendor = vendor();
        let player = enter(&world, 1);
        order(&player, 0.0, &vendor, vec![SpellRecord::default(); 2]);
        let landed = |stage: &Stage| matches!(stage, Stage::Landed(..));
        let now = wait_for(&world, &vendor, 0.0, landed);
        let first = player.take_services(now);
        // The vendor lost its patience once, and that's enough.
        let now = wait_for(&world, &vendor, now, |it| matches!(it, Stage::Casting(_)));
        let now = wait_for(&world, &vendor, now, |it| !matches!(it, Stage::Casting(_)));
        assert!(matches!(stage(&world, &vendor), Some(Stage::Resting(..))));
        assert_eq!(world.lock().sessions[&1].services.len(), 1);
        player.keep_services(now, now + 5.0, first);
        assert!(matches!(stage(&world, &vendor), Some(Stage::Resting(..))));
        let next = player.next_service(now).unwrap();
        assert!((next - 5.0).abs() < 1e-6, "{next}");
        assert!(player.take_services(now + 4.9).is_empty());
        let taken = player.take_services(now + 5.0);
        assert_eq!(taken.len(), 2);
        for service in &taken {
            player.end_service(now + 5.0, service);
        }

        // Now that the store works again, it waits for that again.
        order(&player, now + 5.0, &vendor, vec![SpellRecord::default()]);
        wait_for(&world, &vendor, now + 5.0, landed);
    }

    /// Its connection may have the spell already, but can't tell the vendor anymore.
    #[test]
    fn a_vendor_does_not_wait_for_someone_who_is_gone() {
        let is_landed = |it: &Stage| matches!(it, Stage::Landed(..));
        type Leave = fn(&Arc<World>, Presence, f64) -> Option<Presence>;
        let ways: [Leave; 3] = [
            // On another connection, which takes the place of the first
            |world, _, _| Some(enter(world, 1)),
            |_, player, now| {
                player.log_off(now);
                Some(player)
            },
            // The connection broke.
            |_, _, _| None,
        ];
        for (way, leave) in ways.into_iter().enumerate() {
            for is_taken in [false, true] {
                let world = Arc::new(World::new());
                let vendor = vendor();
                let player = enter(&world, 1);
                order(&player, 0.0, &vendor, vec![SpellRecord::default()]);
                let now = wait_for(&world, &vendor, 0.0, is_landed);
                if is_taken {
                    assert_eq!(player.take_services(now).len(), 1);
                }
                world.expire(now + 0.1);
                assert!(stage(&world, &vendor).as_ref().is_some_and(is_landed));
                let _other = leave(&world, player, now + 0.1);
                let rests = matches!(stage(&world, &vendor), Some(Stage::Resting(..)));
                assert!(rests, "{way} {is_taken}");
            }
        }
    }
}
