//! Archers in their stance: they raise the bow, and put an arrow on it.
//!
//! Nothing here runs by itself: `State::go_on_nocking` does what's due.

use asheron_rs::enums::EquipMask;

use super::fights::{Fight, is_due, since};
use super::{Session, State};
use crate::bows::{RAISING_TIME, reload};
use crate::items::Item;
use crate::movement::Stance;
use crate::skills::QUICKNESS;

/// What an archer does with the next arrow.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Nocking {
    /// Nothing, as they aren't ready to shoot.
    #[default]
    Idle,
    /// They raise the bow until then.
    Raising(f64),
    /// They put the arrow on it until then.
    Reloading(f64),
    /// One of the arrows with this ID is in their hand.
    Nocked(u32),
}

impl Session {
    fn worn_in(&self, slots: EquipMask) -> Option<&Item> {
        let mut held = self.held.iter();
        held.find(|item| item.worn_in() == Some(slots))
    }

    /// The bow that the character holds.
    pub(super) fn bow(&self) -> Option<&Item> {
        self.worn_in(EquipMask::MISSILE_WEAPON)
    }

    /// The arrows for that bow.
    pub(super) fn arrows(&self) -> Option<&Item> {
        let kind = self.bow()?.stack.definition.ammunition_type?;
        let ammunition = self.worn_in(EquipMask::AMMUNITION)?;
        (ammunition.stack.definition.ammunition_type == Some(kind)).then_some(ammunition)
    }

    pub(super) fn lacks_arrows(&self) -> bool {
        self.bow().is_some() && self.arrows().is_none()
    }

    /// The ID of the arrows of which one is in the character's hand.
    pub(super) fn nocked(&self) -> Option<u32> {
        match self.nocking {
            Nocking::Nocked(arrows) => Some(arrows),
            _ => None,
        }
    }

    /// Start to get an arrow ready, if the character is in the stance for that and
    /// didn't yet.
    pub(super) fn raise_bow(&mut self, now: f64) {
        let is_ready = self.body.state().motion.stance == Stance::Bow;
        if is_ready && self.nocking == Nocking::Idle {
            self.nocking = Nocking::Raising(now + RAISING_TIME);
        }
    }

    /// The arrow goes back to the others.
    pub(super) fn put_arrow_away(&mut self) {
        if let Nocking::Nocked(arrows) = std::mem::take(&mut self.nocking) {
            self.tell_own(Fight::Unnocked(arrows));
        }
    }

    /// Do what's due with the next arrow. Returns whether it's in the hand now.
    fn go_on_nocking(&mut self, now: f64) -> bool {
        if self.is_falling() || self.body.state().motion.stance != Stance::Bow {
            self.put_arrow_away();
            return false;
        }
        if let Nocking::Raising(at) = self.nocking
            && is_due(at, now)
        {
            let body = self.body.state();
            let bow = self.bow().and_then(|bow| bow.stack.definition.weapon_time);
            // Nobody does that in the air, or before the client has loaded the place.
            let Some(time) = bow.filter(|_| body.jump.is_none() && !body.hidden) else {
                return false;
            };
            let quickness = self.details.traits.attributes[QUICKNESS];
            let (speed, seconds) = reload(quickness, time);
            let state = self.body.reload(speed);
            self.nocking = Nocking::Reloading(since(at, now) + seconds);
            self.tell_own(Fight::Stance {
                state,
                is_forced: false,
            });
        }
        if let Nocking::Reloading(at) = self.nocking
            && is_due(at, now)
            && let Some(arrows) = self.arrows().map(|arrows| arrows.id)
        {
            self.nocking = Nocking::Nocked(arrows);
            if let Some(state) = self.body.end_reload() {
                self.tell_own(Fight::Stance {
                    state,
                    is_forced: false,
                });
            }
            self.tell_own(Fight::Nocked(arrows));
            return true;
        }
        false
    }
}

impl State {
    /// Do what's due with the arrows of everyone who's in the stance for a bow.
    pub(super) fn go_on_nocking(&mut self, now: f64) {
        let mut nocked = Vec::new();
        for (id, session) in &mut self.sessions {
            let is_busy = matches!(session.nocking, Nocking::Raising(_) | Nocking::Reloading(_));
            if is_busy && session.go_on_nocking(now) {
                nocked.push((*id, *session.body.announced(), *session.body.position()));
            }
        }
        for (id, announced, here) in nocked {
            self.tell_near([announced, here], Some(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use asheron_rs::enums::{CombatMode, DamageType};

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::bows::{TRAINING_ARROW, TRAINING_SHORTBOW};
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::definitions::temporary;
    use crate::items::{Stack, WORN};
    use crate::movement::Forward;
    use crate::store::Played;
    use crate::world::player_deaths::Blow;
    use crate::world::{Presence, Sighting, World};

    const ARROWS: u32 = 0x8000_0002;
    /// They put the arrow on the bow then.
    const RELOADING: f64 = 0.6;
    const READY: f64 = 1.2;

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let stats = CharacterStats::new();
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let played = Played::default();
        let mut player = world.enter(0.0, fellow, setup, id.to_string(), stats, played);
        player.finish_loading(0.0);
        player.look(0.0);
        player
    }

    fn worn(id: u32, class: u32, slots: EquipMask) -> Item {
        let definition = temporary().into_iter().find(|it| it.class == class);
        Item {
            id,
            stack: Stack::new(definition.unwrap(), 1).unwrap(),
            container: WORN,
            place: slots.bits(),
        }
    }

    /// Player 1, who starts to raise a bow at 0.
    fn archer(world: &Arc<World>) -> Presence {
        let archer = enter(world, 1);
        archer.hold(&[
            worn(0x8000_0001, TRAINING_SHORTBOW, EquipMask::MISSILE_WEAPON),
            worn(ARROWS, TRAINING_ARROW, EquipMask::AMMUNITION),
        ]);
        archer.change_stance(0.0, CombatMode::MISSLE);
        archer
    }

    fn forward(world: &World) -> Option<Forward> {
        world.lock().sessions[&1].body.state().motion.forward
    }

    fn nocks(archer: &mut Presence, now: f64) -> bool {
        let seen = archer.look(now);
        seen.contains(&Sighting::Fight(Fight::Nocked(ARROWS)))
    }

    #[test]
    fn the_dead_do_not_reload() {
        for died_at in [0.1, RELOADING] {
            let world = Arc::new(World::new());
            let mut archer = archer(&world);
            world.expire(died_at);
            let blow = Blow {
                by: 9,
                name: "Tan Rat",
                kind: DamageType::SLASHING,
                is_critical: false,
            };
            world.lock().hurt_player(died_at, 1, u32::MAX, &blow);
            for now in [RELOADING, 1.05] {
                world.expire(now);
                assert_eq!(forward(&world), Some(Forward::Dead), "{died_at}");
                assert!(!nocks(&mut archer, now), "{died_at}");
            }
        }
    }

    /// Healing and crafting have gestures of their own, which end other poses.
    #[test]
    fn an_archer_who_does_something_else_meanwhile_stops_reloading() {
        let world = Arc::new(World::new());
        let mut archer = archer(&world);
        world.expire(RELOADING);
        assert!(matches!(forward(&world), Some(Forward::Reload(_))));
        archer.clap(RELOADING).unwrap();
        world.expire(READY);
        assert!(nocks(&mut archer, READY));
        assert_eq!(forward(&world), None);
    }

    #[test]
    fn whoever_logs_off_puts_the_arrow_away() {
        let world = Arc::new(World::new());
        let mut watcher = enter(&world, 2);
        let archer = archer(&world);
        world.expire(RELOADING);
        world.expire(READY);
        let holds = |it: &Sighting| matches!(it, Sighting::Holds(held) if held.item.id == ARROWS);
        assert!(watcher.look(READY).iter().any(holds));
        archer.log_off(READY).unwrap();
        let seen = watcher.look(READY);
        assert!(seen.contains(&Sighting::PutAway(ARROWS)), "{seen:?}");
    }
}
