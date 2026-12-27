//! Casting spells: whom they can reach, what they do, and what others see of that.
//! `connection::casting` decides when.

use std::panic::AssertUnwindSafe;

use asheron_rs::enums::{DamageType, Sound, WeenieError};
use tokio::sync::OnceCell;

use super::deaths::Hurt;
use super::examine::roll;
use super::fights::Fight;
use super::flights::{Flying, Throw};
use super::healing::{HEALTH, MANA};
use super::{Presence, Session, State, World};
use crate::combat::hit_chance;
use crate::deaths::describe_kill;
use crate::emotes::Pose;
use crate::movement::{Snapshot, Stance};
use crate::spells::{SpellEffect, SpellRecord};
use crate::store::{Store, StoreError};

/// How fast characters turn, in radians per second: `TurnRight` in the motion table of
/// characters (0x09000001 in client_portal.dat).
const TURNING_SPEED: f64 = 1.5;
/// Someone who has to turn less than this already faces the target.
const FACING: f64 = 0.01;

/// Mana for a spell that fizzles, as in ACE and GDLE.
const FIZZLE_COST: u32 = 5;
/// ACE's `PlayScript::Fizzle`. asheron-rs has no names for these.
pub(crate) const FIZZLE: i32 = 0x51;

/// All spells. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Spells(AssertUnwindSafe<OnceCell<Vec<SpellRecord>>>);

impl World {
    /// The spell with this number. Loads the spells unless the world has them already.
    pub(crate) async fn spell(
        &self,
        store: &dyn Store,
        id: u16,
    ) -> Result<Option<SpellRecord>, StoreError> {
        let spells = self.spells.0.get_or_try_init(|| store.spells()).await?;
        Ok(spells.iter().find(|spell| spell.id == id).cloned())
    }
}

/// What these spells do to health: `Health` in ACE's `DamageType`, which asheron-rs
/// doesn't have.
const LOST_HEALTH: DamageType = DamageType::from_bits_retain(0x80);

/// Why a spell can't be cast.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Refusal {
    /// It isn't for this target, which has this name.
    WrongTarget(String),
    Error(WeenieError),
}

impl From<WeenieError> for Refusal {
    fn from(error: WeenieError) -> Self {
        Self::Error(error)
    }
}

/// A spell that someone casts.
#[derive(Clone, Debug)]
pub(crate) struct Cast {
    pub(crate) spell: SpellRecord,
    pub(crate) effect: SpellEffect,
    pub(crate) pose: Pose,
    pub(crate) target: u32,
    /// How good the caster is in the spell's school. 0 if they aren't trained.
    pub(crate) skill: u32,
    pub(crate) fizzles: bool,
}

impl Cast {
    pub(crate) fn cost(&self) -> u32 {
        if self.fizzles {
            FIZZLE_COST
        } else {
            self.spell.mana
        }
    }
}

/// What the caster reads about the target's death.
pub(crate) type Kill = String;

/// How a spell went. What everyone sees is told separately.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Landing {
    /// The effect plays at this speed.
    Fizzled(f32),
    /// The target isn't there anymore, or can't be attacked now.
    Failed(WeenieError),
    Resisted(String),
    Healed(u32),
    Harmed(String, u32, Option<Kill>),
    /// It's on its way now.
    Launched(Flying),
    /// It works on the caster once `connection::enchantments` has stored it.
    Enchanted,
    /// This monster's armor is less now. `true` if it was already.
    Imperiled(String, bool),
    /// How much the caster got.
    Drained(String, u32, Option<Kill>),
}

impl Presence {
    /// Whether the player can cast this now. Returns how long the character turns to
    /// the target first, in seconds.
    pub(crate) fn aim(&self, cast: &Cast) -> Result<f64, Refusal> {
        let state = self.world().ok_or(WeenieError::ActionCancelled)?;
        let session = state.sessions.get(&self.character);
        let session = session.ok_or(WeenieError::ActionCancelled)?;
        session.check_magic()?;
        let angle = self.angle_to_target(&state, cast)?;
        if session.details.traits.vitals[MANA] < cast.cost() {
            return Err(WeenieError::YouDontHaveEnoughManaToCast.into());
        }
        Ok(if angle < FACING {
            0.0
        } else {
            angle / TURNING_SPEED
        })
    }

    /// The angle between where the character looks and the target, if the spell can
    /// reach that.
    fn angle_to_target(&self, state: &State, cast: &Cast) -> Result<f64, Refusal> {
        let here = *state
            .sessions
            .get(&self.character)
            .ok_or(WeenieError::ActionCancelled)?
            .body
            .position();
        let is_own = cast.target == self.character;
        let is_for_self = matches!(
            cast.effect,
            SpellEffect::HealSelf | SpellEffect::EnchantSelf
        );
        if is_for_self && is_own {
            return Ok(0.0);
        }
        let monster = state
            .monsters
            .in_sight(&here, &self.seen_monsters, cast.target);
        let Some((monster, _)) = monster else {
            // TODO: Player killers can't cast spells at each other yet. That needs their
            // Magic Defense, `State::is_shielded`, and what the target reads.
            let player = self.player_in_sight(state, &here, cast.target);
            let player = player.map(|player| player.avatar.name.clone());
            let own = state.sessions.get(&self.character).filter(|_| is_own);
            let name = player.or_else(|| Some(own?.avatar.name.clone()));
            let npc = self.npc_in_sight(&here, cast.target);
            let name = name.or_else(|| Some(npc?.name.clone()));
            return Err(match name {
                Some(name) => Refusal::WrongTarget(name),
                None => WeenieError::TargetNotAcquired.into(),
            });
        };
        if is_for_self {
            return Err(Refusal::WrongTarget(monster.name.clone()));
        }
        let allowed = state.may_attack(self.character, cast.target);
        allowed.map_err(|_| WeenieError::ActionCancelled)?;
        if !here.is_in_range(&monster.position, cast.spell.reach(cast.skill)) {
            return Err(WeenieError::MissileOutOfRange.into());
        }
        Ok(here.angle_to(&monster.position))
    }

    /// The lifestone doesn't protect those who cast spells. In ACE, that ends when they
    /// start (`MagicState.OnCastStart`).
    pub(crate) fn give_up_protection(&self) {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        if let Some(session) = session {
            session.give_up_protection();
        }
    }

    /// Have the character turn to something. Its client is told with the next news.
    pub(crate) fn turn_to(&self, target: u32) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        let here = *session.body.position();
        let turn = |state| Fight::Turn {
            by: self.character,
            state,
            target,
        };
        let [own, others] = session.body.turn_to().map(turn);
        session.tell_own(own);
        state.show_fight(&here, Some(self.character), &others);
    }

    /// Say the words of a spell, and begin its gesture. Returns how the character moves,
    /// for its own client. A lot can have happened while it turned.
    pub(crate) fn begin_cast(&self, now: f64, cast: &Cast) -> Result<Snapshot, Refusal> {
        let mut state = self.world().ok_or(WeenieError::ActionCancelled)?;
        let session = state.sessions.get(&self.character);
        session.ok_or(WeenieError::ActionCancelled)?.check_magic()?;
        self.angle_to_target(&state, cast)?;
        let target = state.monsters.place(cast.target);
        let session = state.sessions.get_mut(&self.character);
        let session = session.ok_or(WeenieError::ActionCancelled)?;
        if let Some(target) = target {
            // Its client may not have said so yet.
            session.body.face(&target);
        }
        let here = *session.body.position();
        let words = Fight::Words {
            by: self.character,
            name: session.avatar.name.clone(),
            text: cast.spell.words.clone(),
        };
        let body = session.body.pose(cast.pose);
        state.show_fight(&here, Some(self.character), &words);
        state.announce(self.character, now);
        Ok(body)
    }

    /// The gesture got to where the spell works. This takes the mana in any case. `None`
    /// if the character isn't in the world anymore.
    pub(crate) fn land_cast(&self, now: f64, cast: &Cast) -> Option<Landing> {
        let mut state = self.world()?;
        let state = &mut *state;
        let session = state.sessions.get_mut(&self.character)?;
        if session.leaves_at.is_some() || session.is_falling() {
            return None;
        }
        // They may have put the wand away.
        let is_ready = session.body.state().motion.stance == Stance::Magic;
        let has_mana = session.details.traits.vitals[MANA] >= cast.cost();
        let here = *session.body.position();
        state.spend(now, self.character, MANA, cast.cost());
        let resisted = Fight::Sound {
            by: cast.target,
            sound: Sound::ResistSpell,
        };
        // It can die now.
        let there = state.monsters.place(cast.target);
        let landing = if cast.fizzles || !is_ready || !has_mana {
            Landing::Fizzled(roll() as f32)
        } else {
            self.work(state, now, cast)
        };
        let seen = match &landing {
            // `State::launch` told everyone, and `show_enchanted` does once it's stored.
            Landing::Failed(_) | Landing::Launched(_) | Landing::Enchanted => None,
            Landing::Fizzled(speed) => Some((here, effect(self.character, FIZZLE, *speed))),
            Landing::Resisted(_) => there.map(|there| (there, resisted)),
            _ => {
                let there = there.unwrap_or(here);
                let script = cast.spell.script as i32;
                // In the captures, these had speed 0.
                Some((there, effect(cast.target, script, 0.0)))
            }
        };
        if let Some((place, seen)) = seen {
            state.show_fight(&place, Some(self.character), &seen);
        }
        Some(landing)
    }

    /// Show the others near that a spell works on the character itself, once it's stored.
    pub(crate) fn show_enchanted(&self, cast: &Cast) {
        let Some(mut state) = self.world() else {
            return;
        };
        let session = state.sessions.get(&self.character);
        let Some(here) = session.map(|session| *session.body.position()) else {
            return;
        };
        let seen = effect(self.character, cast.spell.script as i32, 0.0);
        state.show_fight(&here, Some(self.character), &seen);
    }

    fn work(&self, state: &mut State, now: f64, cast: &Cast) -> Landing {
        match self.angle_to_target(state, cast) {
            Ok(_) => {}
            Err(Refusal::Error(error)) => return Landing::Failed(error),
            Err(Refusal::WrongTarget(_)) => return Landing::Failed(WeenieError::TargetNotAcquired),
        }
        let Some(session) = state.sessions.get(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        let traits = &session.details.traits;
        let missing = traits.max_vitals[HEALTH].saturating_sub(traits.vitals[HEALTH]);
        if cast.effect == SpellEffect::HealSelf {
            let healed = state.restore(now, self.character, HEALTH, cast.spell.points(roll()));
            return Landing::Healed(healed.unwrap_or_default());
        }
        if cast.effect == SpellEffect::EnchantSelf {
            return Landing::Enchanted;
        }
        if cast.effect == SpellEffect::Bolt {
            let here = *session.body.position();
            let launched = cast.spell.bolt().and_then(|bolt| {
                let throw = Throw {
                    by: self.character,
                    target: cast.target,
                    spell: cast.spell.clone(),
                    bolt,
                    skill: cast.skill,
                };
                state.launch(now, &here, throw)
            });
            let gone = Landing::Failed(WeenieError::TargetNotAcquired);
            return launched.map_or(gone, Landing::Launched);
        }
        let Some(living) = state.monsters.get_mut(cast.target) else {
            return Landing::Failed(WeenieError::TargetNotAcquired);
        };
        let (me, name) = (self.character, living.monster.name.clone());
        // The same chance as in melee: ACE's `MagicDefenseCheck` in `WorldObject_Magic.cs`.
        if roll() >= hit_chance(cast.skill, living.monster.magic_defense) {
            return Landing::Resisted(name);
        }
        if cast.effect == SpellEffect::Imperil {
            let is_refreshed = living.imperil(now, &cast.spell);
            return Landing::Imperiled(name, is_refreshed);
        }
        if cast.effect == SpellEffect::Harm {
            let hurt = state.hurt_monster(now, me, cast.target, cast.spell.points(roll()));
            let kill = describe(&name, hurt);
            return Landing::Harmed(name, hurt.taken, kill);
        }
        let [taken, gained] = cast.spell.drained(living.health, missing);
        let hurt = state.hurt_monster(now, me, cast.target, taken);
        state.restore(now, me, HEALTH, gained);
        let kill = describe(&name, hurt);
        Landing::Drained(name, gained, kill)
    }
}

fn describe(name: &str, hurt: Hurt) -> Option<Kill> {
    let kill = || describe_kill(name, LOST_HEALTH, false, roll());
    hurt.is_fatal.then(kill)
}

fn effect(on: u32, script: i32, speed: f32) -> Fight {
    Fight::Effect { on, script, speed }
}

impl Session {
    /// Whether the character can cast spells now.
    fn check_magic(&self) -> Result<(), WeenieError> {
        let body = self.body.state();
        if self.leaves_at.is_some() || self.is_falling() {
            Err(WeenieError::ActionCancelled)
        } else if body.motion.stance != Stance::Magic || body.hidden {
            Err(WeenieError::YouAreUnpreparedToCastASpell)
        } else if body.jump.is_some() {
            Err(WeenieError::YouCantDoThatWhileInTheAir)
        } else {
            Ok(())
        }
    }
}
