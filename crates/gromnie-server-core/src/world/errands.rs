//! Walking up to something that a player wants to do something with.
//!
//! The server only tells the client to walk there, and then goes by where the client
//! says that its character is. It doesn't know about walls.

use super::fights::Fight;
use super::{Presence, State};
use crate::movement::{Position, TOUCHING};

/// How close players have to be to NPCs to use them, in meters. It's what retail
/// said for most of them.
pub(crate) const NPC_RADIUS: f32 = 3.0;
/// The same for picking something up, and for giving something to someone or trading
/// with them. Retail walked players this close to anything and anyone.
pub(crate) const ITEM_RADIUS: f32 = 0.6;
/// The same for using a healing kit on someone: retail walked players right up to them.
pub(crate) const HEALING_RADIUS: f32 = 0.0;

/// After this many seconds in the same place, someone doesn't get any nearer. In the captures,
/// retail told 395 players that they can't get there, half of them within 1.4 seconds of
/// setting out. This has to be longer than a second, as the client says once a second where
/// its character is if that changed (`time_between_position_events` in `CmdInterp.c` of the
/// client from September 2013, in Mag-nus/acclient-AI-RE at 6d74cf5).
pub(crate) const STANDING: f64 = 2.0;

/// What a player needs to be near for something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Goal {
    /// To use this
    Use(u32),
    /// To pick up this item
    PickUp(u32),
    /// To give something to this NPC or player
    Give(u32),
    /// To trade with this player
    Trade(u32),
    /// To use a healing kit on this player
    Heal(u32),
}

/// Why someone walks up to something. The client gets other numbers for each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Manner {
    /// To hit it. Whoever `charges` runs faster, but only so far.
    Attack {
        charges: bool,
    },
    /// They want to use it, from this many meters away.
    Use(f32),
    /// They want to go through this portal.
    Enter,
    PickUp,
    Give,
    Trade,
    Heal,
}

/// How far someone got.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Progress {
    pub(crate) here: Position,
    /// Where they go.
    pub(crate) there: Position,
    /// Whether they're as near as the client was told to go.
    pub(crate) is_near: bool,
    /// Whether they can do it from here if they don't get any nearer. Retail didn't have that,
    /// but the client can stop a bit further away than the server thinks, as that doesn't
    /// know how wide everything is, and some clients can't walk.
    pub(crate) is_enough: bool,
}

/// Where a goal is.
struct Way {
    target: u32,
    at: Position,
    manner: Manner,
    progress: Progress,
}

/// How far apart the centers of a player and of something else can be if there's this much
/// space in between, and nobody knows how wide it is.
fn beside(radius: f32) -> f64 {
    f64::from(radius) + TOUCHING
}

impl Presence {
    /// `None` if the client can't know of such a thing, or it's gone.
    fn way_to(&self, state: &State, goal: Goal) -> Option<Way> {
        let here = *state.sessions.get(&self.character)?.body.position();
        let (target, at, manner, reach) = match goal {
            Goal::Use(id) => {
                let (at, manner, reach) = self.way_to_use(state, &here, id)?;
                (id, at, manner, reach)
            }
            Goal::PickUp(id) => {
                let at = self.lying_in_sight(state, id)?.position;
                (id, at, Manner::PickUp, beside(ITEM_RADIUS))
            }
            Goal::Give(id) => {
                let npc = self.npc_in_sight(&here, id).map(|npc| npc.position);
                let at = npc.or_else(|| self.place_of(state, &here, id))?;
                (id, at, Manner::Give, beside(ITEM_RADIUS))
            }
            Goal::Trade(id) => {
                let at = self.place_of(state, &here, id)?;
                (id, at, Manner::Trade, beside(ITEM_RADIUS))
            }
            Goal::Heal(id) => {
                let at = self.place_of(state, &here, id)?;
                (id, at, Manner::Heal, beside(HEALING_RADIUS))
            }
        };
        let is_near = here.is_within(reach, &at);
        let is_enough = is_near || self.can_do_from(state, &here, goal, &at);
        Some(Way {
            target,
            at,
            manner,
            progress: Progress {
                here,
                there: at,
                is_near,
                is_enough,
            },
        })
    }

    /// Whether someone here can do it if they don't get any nearer.
    fn can_do_from(&self, state: &State, here: &Position, goal: Goal, at: &Position) -> bool {
        let session = state.sessions.get(&self.character);
        let container = match goal {
            Goal::Use(id) if self.closes_from_afar(here, id) => return false,
            Goal::Use(id) => self.container_in_sight(state, here, id),
            _ => None,
        };
        match container.zip(session) {
            Some((container, session)) => {
                container.may_stay_open(here, session.avatar.appearance.width())
            }
            None => here.can_reach(at),
        }
    }

    /// Whether this is a vendor whose shop the client is sure to close if the player is any
    /// further away than `way_to_use` says.
    fn closes_from_afar(&self, here: &Position, id: u32) -> bool {
        let npc = self.npc_in_sight(here, id);
        npc.is_some_and(|npc| npc.shop.is_some() && npc.width().is_some())
    }

    /// Where a player is whom this one could deal with.
    fn place_of(&self, state: &State, here: &Position, id: u32) -> Option<Position> {
        let partner = self.partner_in_sight(state, here, id)?;
        Some(*partner.body.position())
    }

    /// Where it is, and how far from its center players can be to use it right away. `None`
    /// if there's nothing with this ID that can be used.
    fn way_to_use(
        &self,
        state: &State,
        here: &Position,
        id: u32,
    ) -> Option<(Position, Manner, f64)> {
        if let Some(way) = self.way_to_container(state, here, id) {
            return Some(way);
        }
        if let Some(portal) = self.portal_in_sight(state, here, id) {
            let radius = portal.use_radius();
            let manner = match portal.is_gateway() {
                true => Manner::Use(radius),
                false => Manner::Enter,
            };
            return Some((portal.position, manner, beside(radius)));
        }
        if let Some(fixture) = self.fixture_in_sight(here, id) {
            let radius = fixture.kind.use_radius()?;
            let from_center = fixture.kind.use_radius_from_center()?;
            return Some((fixture.position, Manner::Use(radius), beside(from_center)));
        }
        let npc = self.npc_in_sight(here, id)?;
        // The client closes a shop once there's more than this between the edges of the two
        // figures, which it checks about once a second (`gmVendorUI::OpenVendor` and
        // `CPlayerSystem::CalculateObjectRangeChecks` of the client from September 2013, in
        // Mag-nus/acclient-AI-RE). ACE measures it like that too (`GetCylinderDistance`).
        //
        // In the retail captures, players who were told to walk to a vendor stood more than
        // 3 m from its center, 109 of 110 times, and all 396 who weren't stood nearer. The
        // client is done at once if they're near enough already. TODO: do that too, see
        // `containers`.
        let own = state
            .sessions
            .get(&self.character)?
            .avatar
            .appearance
            .width();
        let widths = npc.width().map_or(TOUCHING, |width| width + own);
        let reach = f64::from(NPC_RADIUS) + widths;
        Some((npc.position, Manner::Use(NPC_RADIUS), reach))
    }

    /// `None` if the goal is gone.
    pub(crate) fn progress_to(&self, goal: Goal) -> Option<Progress> {
        let state = self.world()?;
        Some(self.way_to(&state, goal)?.progress)
    }

    /// Have the character walk up to something. Returns whether it has to: not if
    /// it's near already, or if there's nothing to walk to.
    pub(crate) fn set_out(&self, now: f64, goal: Goal) -> bool {
        let Some(mut state) = self.world() else {
            return false;
        };
        let Some(way) = self
            .way_to(&state, goal)
            .filter(|way| !way.progress.is_near)
        else {
            return false;
        };
        let session = state.sessions.get_mut(&self.character);
        let Some(session) = session.filter(|it| !it.is_falling()) else {
            return false;
        };
        session.give_up();
        let here = *session.body.position();
        let (own, others) = session.body.approach(now);
        let approach = |state| Fight::Approach {
            by: self.character,
            state,
            target: way.target,
            at: way.at,
            manner: way.manner,
        };
        session.tell_own(approach(own));
        if let Some(others) = others {
            state.show_fight(&here, Some(self.character), &approach(others));
        }
        true
    }

    /// Whether the server has the character walk up to something, as far as it knows. Not to
    /// something that it attacks.
    pub(crate) fn walks_on(&self) -> bool {
        let state = self.world();
        let state = state.as_ref();
        let session = state.and_then(|state| state.sessions.get(&self.character));
        session.is_some_and(|it| it.body.walks_on() && !it.is_approaching())
    }

    /// Have the character stop where it is. That also ends an attack on something that it still
    /// runs to, as it wouldn't get there.
    pub(crate) fn halt(&self, now: f64) {
        let Some(mut state) = self.world() else {
            return;
        };
        let session = state.sessions.get_mut(&self.character);
        // Whoever just died doesn't get up.
        if let Some(session) = session.filter(|it| !it.is_falling()) {
            if session.is_approaching() {
                session.give_up();
            }
            let own = session.body.halt();
            session.tell_own(Fight::Stance {
                state: own,
                is_forced: false,
            });
            state.announce(self.character, now);
        }
    }
}
