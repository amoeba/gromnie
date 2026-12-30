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

use super::casting::TURNING_SPEED;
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
    spell: SpellRecord,
}

/// What the vendor does about the first order.
#[derive(Clone, Copy, Debug)]
enum Stage {
    /// It turns to the player until then.
    Turning(f64),
    /// The spell works then.
    Casting(f64),
    /// The spell worked at the first time. The player's connection stores that, but the vendor
    /// goes on at the second one in any case.
    Landed(f64, f64),
    /// It's done with that order, and takes the next one then.
    Resting(f64),
}

#[derive(Debug)]
struct Server {
    npc: Arc<Npc>,
    orders: VecDeque<Order>,
    stage: Stage,
}

/// The vendors who have something to do, by their IDs.
#[derive(Debug, Default)]
pub(super) struct Services(BTreeMap<u32, Server>);

/// A spell of a vendor that reached a player. The player's connection has to store what it does.
#[derive(Clone, Debug)]
pub(crate) struct Service {
    vendor: u32,
    /// The name of the vendor
    pub(crate) by: String,
    pub(crate) spell: SpellRecord,
}

impl State {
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
                Stage::Landed(at, until) if is_due(until, now) => self.end_service(vendor, at),
                Stage::Resting(until) if is_due(until, now) => {
                    self.next_service(vendor, since(until, now));
                }
                _ => return,
            }
        }
    }

    /// Whether a spell of this NPC reaches the player.
    fn is_served_by(&self, npc: &Npc, buyer: u32) -> bool {
        self.sessions.get(&buyer).is_some_and(|session| {
            session.leaves_at.is_none()
                && !session.is_falling()
                && session.body.position().can_see(&npc.position, true)
        })
    }

    /// Begin with the first order of someone who's still there.
    fn next_service(&mut self, vendor: u32, at: f64) {
        let Some(mut server) = self.services.0.remove(&vendor) else {
            return;
        };
        while let Some(order) = server.orders.front() {
            if self.is_served_by(&server.npc, order.buyer) {
                break;
            }
            server.orders.pop_front();
        }
        let first = server.orders.front().map(|order| order.buyer);
        let there = first.and_then(|buyer| self.sessions.get(&buyer));
        let Some((target, there)) = first.zip(there.map(|it| *it.body.position())) else {
            return;
        };
        let npc = server.npc.clone();
        let angle = self.state_of_npc(&npc).position.angle_to(&there);
        let turns = angle >= SMALLEST_TURN;
        server.stage = Stage::Turning(at + if turns { angle / TURNING_SPEED } else { 0.0 });
        self.services.0.insert(vendor, server);
        if turns {
            let turn = Fight::Turn {
                by: vendor,
                state: self.npc_moves(&npc, None),
                target,
            };
            self.show_fight(&npc.position, None, &turn);
        }
    }

    fn cast_service(&mut self, vendor: u32, at: f64) {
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
        server.stage = Stage::Landed(at, now + PATIENCE);
        let npc = server.npc.clone();
        let order = server.orders.pop_front();
        let order = order.filter(|order| self.is_served_by(&npc, order.buyer));
        let session = order.and_then(|order| Some((self.sessions.get_mut(&order.buyer)?, order)));
        match session {
            Some((session, order)) => session.services.push(Service {
                vendor,
                by: npc.name.clone(),
                spell: order.spell,
            }),
            None => self.end_service(vendor, at),
        }
    }

    /// The vendor stands again, once the spell worked at this time.
    fn end_service(&mut self, vendor: u32, at: f64) {
        let Some(server) = self.services.0.get_mut(&vendor) else {
            return;
        };
        server.stage = Stage::Resting(at + PAUSE);
        let npc = server.npc.clone();
        let stands = Fight::Roused {
            monster: vendor,
            state: self.npc_moves(&npc, None),
        };
        self.show_fight(&npc.position, None, &stands);
    }
}

impl Presence {
    /// The player paid this vendor for these spells.
    pub(crate) fn order_services(&self, now: f64, npc: &Arc<Npc>, spells: Vec<SpellRecord>) {
        let Some(mut state) = self.world().filter(|_| !spells.is_empty()) else {
            return;
        };
        // So that it isn't too late for what was due before.
        state.go_on_with_vendor(npc.id, now);
        let server = state.services.0.entry(npc.id).or_insert_with(|| Server {
            npc: npc.clone(),
            orders: VecDeque::new(),
            stage: Stage::Resting(now),
        });
        let buyer = self.character;
        let orders = spells.into_iter().map(|spell| Order { buyer, spell });
        server.orders.extend(orders);
        state.go_on_with_vendor(npc.id, now);
    }

    /// How many seconds it is until a spell that the player paid for works. 0 if one did already.
    pub(crate) fn next_service(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        if !state.sessions.get(&self.character)?.services.is_empty() {
            return Some(0.0);
        }
        let servers = state.services.0.values();
        let times = servers.filter_map(|server| match server.stage {
            Stage::Casting(at) if server.orders.front()?.buyer == self.character => {
                Some(if is_due(at, now) { 0.0 } else { at - now })
            }
            _ => None,
        });
        times.min_by(f64::total_cmp)
    }

    /// The spells of vendors that reached the player since the last time. After storing what
    /// they do, call `end_service` for each.
    pub(crate) fn take_services(&self, now: f64) -> Vec<Service> {
        let Some(mut state) = self.world() else {
            return Vec::new();
        };
        state.go_on_with_services(now);
        let session = state.sessions.get_mut(&self.character);
        session.map_or_else(Vec::new, |it| std::mem::take(&mut it.services))
    }

    /// The player knows what the spell did, so the vendor can go on.
    pub(crate) fn end_service(&self, service: &Service) {
        let Some(mut state) = self.world() else {
            return;
        };
        let server = state.services.0.get(&service.vendor);
        if let Some(Stage::Landed(at, _)) = server.map(|it| it.stage) {
            state.end_service(service.vendor, at);
        }
    }
}
