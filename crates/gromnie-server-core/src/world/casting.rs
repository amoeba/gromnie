//! Casting spells: whom they can reach, what they do, and what others see of that.
//! `connection::casting` decides when.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use asheron_rs::enums::{DamageType, SkillId, Sound, WeenieError, WeenieErrorWithString};
use tokio::sync::OnceCell;

use super::deaths::Earned;
use super::examine::roll;
use super::fights::{self, Fight, MAX_WAITING};
use super::flights::{Flying, Load, Throw};
use super::healing::{HEALTH, MANA};
use super::monster_archery::Archer;
use super::player_deaths::Blow;
use super::{Presence, Session, State, World};
use crate::cloaks::{self, Harm};
use crate::combat::hit_chance;
use crate::deaths::describe_kill;
use crate::emotes::Pose;
use crate::enchantments::{Enchantment, Standing};
use crate::experience::{CharacterStats, find_vital};
use crate::fixtures::{Fixture, Kind};
use crate::items::Definition;
use crate::movement::{Position, Snapshot, Stance};
use crate::portals::Portal;
use crate::spells::{SpellEffect, SpellRecord};
use crate::store::{Store, StoreError};
use crate::ties::Ties;

/// How fast characters turn, in radians per second: `TurnRight` in the motion table of
/// characters (0x09000001 in client_portal.dat).
pub(super) const TURNING_SPEED: f64 = 1.5;
/// Someone who has to turn less than this already faces the target.
pub(super) const FACING: f64 = 0.01;

/// ACE's `PlayScript::Fizzle` and `PlayScript::Hide`. asheron-rs has no names for these.
pub(crate) const FIZZLE: i32 = 0x51;
pub(crate) const HIDE: i32 = 0x74;

/// All spells. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Spells(AssertUnwindSafe<OnceCell<Vec<SpellRecord>>>);

impl Spells {
    /// Loads them unless the world has them already.
    pub(super) async fn all(&self, store: &dyn Store) -> Result<&[SpellRecord], StoreError> {
        let spells = self.0.get_or_try_init(|| store.spells()).await?;
        Ok(spells)
    }
}

impl World {
    /// Loads them unless the world has them already.
    pub(crate) async fn spells(&self, store: &dyn Store) -> Result<&[SpellRecord], StoreError> {
        self.spells.all(store).await
    }

    /// The spell with this number. Loads the spells unless the world has them already.
    pub(crate) async fn spell(
        &self,
        store: &dyn Store,
        id: u16,
    ) -> Result<Option<SpellRecord>, StoreError> {
        let spells = self.spells(store).await?;
        Ok(spells.iter().find(|spell| spell.id == id).cloned())
    }
}

/// How long War Magic makes Void Magic fail after it worked, and the other way round, in seconds.
/// It's between these two, at random each time: `GetCastingPreCheckStatus` in ACE's
/// `Player_Magic.cs`. The texts are from there too. ACE doesn't say where it has this from, and no
/// player did it in the 46 captures with curses of Void Magic.
const CLASH: [f64; 2] = [3.0, 5.0];
const WAR_MAGIC: u32 = SkillId::WarMagic as u32;
const VOID_MAGIC: u32 = SkillId::VoidMagic as u32;

/// What these spells do to health: `Health` in ACE's `DamageType`, which asheron-rs
/// doesn't have.
pub(super) const LOST_HEALTH: DamageType = DamageType::from_bits_retain(0x80);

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

/// The wand whose own spell someone casts.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Source {
    pub(crate) item: u32,
    /// How much of the wand's mana it takes this time.
    pub(crate) mana: u32,
    /// How much the wand had when this began.
    pub(crate) left: u32,
}

/// A spell that someone casts.
#[derive(Clone, Debug)]
pub(crate) struct Cast {
    /// Nobody says words for the spell of a wand, and it takes nothing from the caster.
    pub(crate) source: Option<Source>,
    pub(crate) spell: SpellRecord,
    pub(crate) effect: SpellEffect,
    pub(crate) pose: Pose,
    /// `SpellRecord::power_ups`
    pub(crate) power_ups: Vec<(Pose, f32)>,
    pub(crate) target: u32,
    /// The item that the caster selected, if `target` is whoever holds it.
    pub(crate) held: Option<u32>,
    /// Whether the target is an item that the caster has.
    pub(crate) is_on_own_item: bool,
    /// The name of that item, if the caster wears or holds it.
    pub(crate) worn: Option<String>,
    /// How good the caster is in the spell's school. 0 if they aren't trained. For the spell of
    /// a wand, it's the wand's spellcraft.
    pub(crate) skill: u32,
    /// `Stack::spell_damage` of the wand. The spell fizzles if the caster puts that away, so
    /// it's still the same one when the spell works.
    pub(crate) boost: f32,
    /// `Stack::blow` of the wand, in the same way.
    pub(crate) blow: f32,
    pub(crate) fizzles: bool,
    /// How much of the caster's mana it takes this time.
    pub(crate) mana: u32,
    /// The same if War and Void Magic get in each other's way: see `Presence::clash`.
    pub(crate) mana_if_fizzled: u32,
}

impl Cast {
    /// The gesture with this number, from 0 on. The spell's own is the last.
    fn gesture(&self, number: usize) -> Pose {
        let power_up = self.power_ups.get(number);
        power_up.map_or(self.pose, |(pose, _)| *pose)
    }
}

/// What the caster reads about the target's death.
pub(crate) type Kill = String;

/// Something that isn't a creature, so that only spells for such things can be cast on it.
enum Object {
    Fixture(Arc<Fixture>),
    Portal(Arc<Portal>),
}

impl Object {
    fn position(&self) -> &Position {
        match self {
            Self::Fixture(fixture) => &fixture.position,
            Self::Portal(portal) => &portal.position,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Fixture(fixture) => &fixture.name,
            Self::Portal(portal) => &portal.name,
        }
    }

    /// As in ACE, the spells for locks also work on doors and chests without one
    /// (`VerifyNonComponentTargetType` in `Player_Magic.cs`). In the captures, someone cast one on
    /// such a door.
    fn is_for(&self, effect: SpellEffect) -> bool {
        match self {
            Self::Fixture(fixture) => match fixture.kind {
                Kind::Lifestone => effect == SpellEffect::TieLifestone,
                Kind::Door | Kind::Chest(_) => effect == SpellEffect::EnchantLock,
                _ => false,
            },
            Self::Portal(_) => matches!(
                effect,
                SpellEffect::TieFirstPortal | SpellEffect::TieSecondPortal
            ),
        }
    }
}

/// How a spell went. What everyone sees is told separately.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Landing {
    /// The effect plays at this speed.
    Fizzled(f32),
    /// The target isn't there anymore, or can't be attacked now.
    Failed(WeenieError),
    Resisted(String),
    /// This item in the target's hands resisted, with the target's Magic Defense.
    ItemResisted(u32, String),
    /// They can't harm this player, and both were told why.
    Refused,
    /// The lifestone protects the target, as everyone near sees.
    Shielded,
    /// The caster got this much of this vital.
    Restored(u32, &'static str),
    /// The first of the caster's vitals lost this much, and the second got this much.
    Moved([(u32, &'static str); 2]),
    Harmed(String, u32, Option<Kill>),
    /// It's on its way now.
    Launched(Vec<Flying>),
    /// It works on the caster once `connection::enchantments` has stored it.
    Enchanted,
    /// It ends spells on the caster once `connection::enchantments` has stored that.
    Dispels,
    /// It works on this monster, next to others of its category.
    Weakened(String, Standing),
    /// It works on this door or chest, next to others of its category.
    EnchantedLock(String, Standing),
    /// It works on this item of a monster, next to others of its category.
    WeakenedItem(u32, String, Standing),
    /// It works on this item of another player once `connection::casting` has stored it.
    HarmsItem(u32),
    /// This other player got this much of this vital.
    Helped(String, u32, &'static str),
    /// It works on some items of the caster, or of another player, once `connection::casting` has
    /// stored that.
    Protects,
    /// It works on this other player once `connection::enchantments` has stored it.
    EnchantedOther(String),
    /// It ends spells on this other player once `connection::enchantments` has stored that.
    DispelsOther(String),
    /// How much the caster got.
    Drained(String, u32, Option<Kill>),
    /// The caster is tied to something now, which this says.
    Tied(WeenieError),
    /// The spell did nothing, which this says. It looks as if it had worked.
    Useless(WeenieError),
    /// The caster arrives there in a moment.
    Recalls(Position),
    /// Where this portal leads, the gateway will lead too once `summon` opens it.
    Summons(Arc<Portal>),
}

impl Landing {
    /// What it's seen or heard on, if the spell was cast on `target`.
    pub(crate) fn seen_on(&self, target: u32) -> u32 {
        match self {
            Self::ItemResisted(item, _) | Self::WeakenedItem(item, ..) => *item,
            _ => target,
        }
    }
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
        if session.details.traits.vitals[MANA] < cast.mana {
            return Err(WeenieError::YouDontHaveEnoughManaToCast.into());
        }
        if cast.source.is_some_and(|it| it.left < it.mana) {
            return Err(WeenieError::ItemDoesntHaveEnoughMana.into());
        }
        Ok(if angle < FACING {
            0.0
        } else {
            angle / TURNING_SPEED
        })
    }

    /// The fixture or portal with this ID, if someone at `here` sees it.
    fn object_in_sight(&self, state: &State, here: &Position, id: u32) -> Option<Object> {
        let fixture = self.fixture_in_sight(here, id).map(Object::Fixture);
        fixture.or_else(|| self.portal_in_sight(state, here, id).map(Object::Portal))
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
        let is_for_self = cast.effect.is_for_self();
        // As in ACE, spells for others work on the caster too. No capture shows that.
        let is_for_caster = is_own && (is_for_self || cast.effect.helps_others());
        if is_for_caster || cast.is_on_own_item {
            return Ok(0.0);
        }
        if cast.effect.is_for_objects()
            && let Some(object) = self.object_in_sight(state, &here, cast.target)
        {
            if !object.is_for(cast.effect) {
                return Err(Refusal::WrongTarget(object.name().into()));
            }
            if !here.is_in_range(object.position(), cast.spell.reach(cast.skill)) {
                return Err(WeenieError::MissileOutOfRange.into());
            }
            return Ok(here.angle_to(object.position()));
        }
        if cast.effect.is_for_items()
            && let Some(spot) = self.lying_in_sight(state, cast.target)
        {
            if !here.is_in_range(&spot.position, cast.spell.reach(cast.skill)) {
                return Err(WeenieError::MissileOutOfRange.into());
            }
            return Ok(here.angle_to(&spot.position));
        }
        let monster = state
            .monsters
            .in_sight(&here, &self.seen_monsters, cast.target);
        // For spells, pets are as good as not there. They aren't for anyone but monsters.
        let monster = monster.filter(|(it, _)| !state.monsters.is_pet(it.id));
        let monster = monster.map(|(it, _)| (it.position, it.name.clone()));
        let player = self.player_in_sight(state, &here, cast.target);
        let player = player.map(|it| (*it.body.position(), it.avatar.name.clone()));
        let Some((there, name)) = monster.or(player) else {
            let own = state.sessions.get(&self.character).filter(|_| is_own);
            let name = own.map(|it| it.avatar.name.clone());
            let npc = self.npc_in_sight(&here, cast.target);
            let name = name.or_else(|| Some(npc?.name.clone()));
            return Err(match name {
                Some(name) => Refusal::WrongTarget(name),
                None => WeenieError::TargetNotAcquired.into(),
            });
        };
        if is_for_self || cast.effect.is_for_objects() {
            return Err(Refusal::WrongTarget(name));
        }
        // As in ACE, only the end of the spell shows whether both are killers.
        if state.may_attack(self.character, cast.target) == Err(fights::Refusal::Impossible) {
            return Err(WeenieError::ActionCancelled.into());
        }
        if !here.is_in_range(&there, cast.spell.reach(cast.skill)) {
            return Err(WeenieError::MissileOutOfRange.into());
        }
        Ok(here.angle_to(&there))
    }

    /// The character is about to cast a spell. It fails if they leave the stance for that
    /// from now on. The lifestone doesn't protect those who cast spells: in ACE, that ends
    /// when they start (`MagicState.OnCastStart`).
    pub(crate) fn start_cast(&self) {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        if let Some(session) = session {
            session.left_magic = false;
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

    /// Say the words of a spell, and begin its first gesture. Returns how the character moves,
    /// for its own client. A lot can have happened while it turned.
    pub(crate) fn begin_cast(&self, now: f64, cast: &Cast) -> Result<Snapshot, Refusal> {
        let mut state = self.world().ok_or(WeenieError::ActionCancelled)?;
        let session = state.sessions.get(&self.character);
        let session = session.ok_or(WeenieError::ActionCancelled)?;
        session.check_magic()?;
        if session.left_magic {
            return Err(WeenieError::YouAreUnpreparedToCastASpell.into());
        }
        self.angle_to_target(&state, cast)?;
        let here = *session.body.position();
        let target = state.place_of(cast.target);
        let target = target.or_else(|| {
            let object = self.object_in_sight(&state, &here, cast.target);
            let object = object.map(|it| *it.position());
            object.or_else(|| Some(self.lying_in_sight(&state, cast.target)?.position))
        });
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
        let first = cast.gesture(0);
        let body = session.body.pose(first);
        if cast.source.is_none() {
            state.show_fight(&here, Some(self.character), &words);
        }
        state.announce(self.character, now);
        Ok(body)
    }

    /// What the caster reads if this spell of War or Void Magic fails, as one of the other school
    /// worked a moment ago. As in ACE, a spell of a third school since then helps.
    pub(crate) fn clash(&self, now: f64, cast: &Cast) -> Option<&'static str> {
        let state = self.world()?;
        let (last, worked) = state.sessions.get(&self.character)?.last_school?;
        let text = match (last, cast.spell.skill) {
            (WAR_MAGIC, VOID_MAGIC) => {
                "The Elemental energies permeating your blood cause this Void magic to fail."
            }
            (VOID_MAGIC, WAR_MAGIC) => {
                "The Nether energies permeating your blood cause this War magic to fail."
            }
            _ => return None,
        };
        let [least, most] = CLASH;
        (now - worked < least + roll() * (most - least)).then_some(text)
    }

    /// A gesture is over, so begin the one with this number, as in `Cast::gesture`. Returns how the
    /// character moves, for its own client. `None` if they can't cast anything now: then the spell
    /// fizzles once it would have worked.
    pub(crate) fn go_on_with_cast(&self, now: f64, cast: &Cast, number: usize) -> Option<Snapshot> {
        let mut state = self.world()?;
        let session = state.sessions.get_mut(&self.character)?;
        if session.leaves_at.is_some() || session.is_falling() || !session.is_still_casting() {
            return None;
        }
        let body = session.body.pose(cast.gesture(number));
        state.announce(self.character, now);
        Some(body)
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
        let is_ready = session.is_still_casting();
        let has_mana = session.details.traits.vitals[MANA] >= cast.mana;
        let here = *session.body.position();
        state.spend(now, self.character, MANA, cast.mana);
        // It can die now.
        let there = state.place_of(cast.target).or_else(|| {
            let object = self.object_in_sight(state, &here, cast.target)?;
            Some(*object.position())
        });
        let landing = if cast.fizzles || !is_ready || !has_mana {
            Landing::Fizzled(roll() as f32)
        } else {
            let landing = self.work(state, now, cast);
            // As in ACE (`DoCastSpell_Inner` in `Player_Magic.cs`), a spell doesn't count if the
            // target is gone, or is a player whom the caster can't harm. A bolt still flies at those.
            let may_attack = state.may_attack(self.character, cast.target);
            let counts = match landing {
                Landing::Failed(_) | Landing::Refused => false,
                Landing::Launched(_) => !matches!(may_attack, Err(fights::Refusal::Mismatch(_))),
                _ => true,
            };
            if let Some(session) = state.sessions.get_mut(&self.character).filter(|_| counts) {
                session.last_school = Some((cast.spell.skill, now));
            }
            landing
        };
        let seen = match &landing {
            // `State::launch` told everyone, and `show_enchanted` or others do once
            // it's stored. `help` told the others.
            Landing::Failed(_) | Landing::Launched(_) => None,
            Landing::Enchanted | Landing::Dispels | Landing::EnchantedOther(_) => None,
            Landing::DispelsOther(_) | Landing::Protects | Landing::HarmsItem(_) => None,
            Landing::Refused | Landing::Shielded | Landing::Helped(..) => None,
            Landing::Tied(_) | Landing::Useless(_) | Landing::Recalls(_) | Landing::Summons(_) => {
                let script = cast.spell.script as i32;
                Some((here, effect(self.character, script, cast.spell.intensity())))
            }
            Landing::Fizzled(speed) => Some((here, effect(self.character, FIZZLE, *speed))),
            Landing::Resisted(_) | Landing::ItemResisted(..) => {
                let resisted = Fight::Sound {
                    by: landing.seen_on(cast.target),
                    sound: Sound::ResistSpell,
                };
                let there = there.or(cast.is_on_own_item.then_some(here));
                there.map(|there| (there, resisted))
            }
            _ => {
                let there = there.unwrap_or(here);
                let script = cast.spell.script as i32;
                let on = landing.seen_on(cast.target);
                Some((there, effect(on, script, cast.spell.intensity())))
            }
        };
        if let Some((place, seen)) = seen {
            state.show_fight(&place, Some(self.character), &seen);
        }
        if let Landing::Recalls(_) = landing {
            let hides = effect(self.character, HIDE, 1.0);
            state.show_fight(&here, Some(self.character), &hides);
        }
        Some(landing)
    }

    /// Show the others near that a spell works on the character itself, once it's stored.
    pub(crate) fn show_enchanted(&self, cast: &Cast) {
        self.show_effect(cast.spell.script as i32, cast.spell.intensity());
    }

    /// Change how hard it is to pick a lock that the character sees. Nothing resists that. In the
    /// captures, only chests with this name did: Chorizite Chest.
    fn enchant_lock(&self, state: &mut State, now: f64, cast: &Cast) -> Landing {
        let session = state.sessions.get(&self.character);
        let here = session.map(|session| *session.body.position());
        let Some(fixture) = here.and_then(|here| self.fixture_in_sight(&here, cast.target)) else {
            return Landing::Failed(WeenieError::TargetNotAcquired);
        };
        let spells = &mut state.lock_spells;
        let standing = spells.enchant(now, fixture.id, &cast.spell, self.character);
        Landing::EnchantedLock(fixture.name.clone(), standing)
    }

    fn work(&self, state: &mut State, now: f64, cast: &Cast) -> Landing {
        match self.angle_to_target(state, cast) {
            Ok(_) => {}
            Err(Refusal::Error(error)) => return Landing::Failed(error),
            Err(Refusal::WrongTarget(_)) => return Landing::Failed(WeenieError::TargetNotAcquired),
        }
        // As in ACE (`VerifyDispelPKStatus` in `WorldObject_Magic.cs`), a fight that began meanwhile
        // also counts.
        let session = state.sessions.get(&self.character);
        if cast.effect.dispels() && session.is_some_and(|it| it.cannot_escape(now)) {
            return Landing::Failed(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        let is_on_ground = self.lying_in_sight(state, cast.target).is_some();
        let is_for_other = cast.target != self.character && !cast.is_on_own_item && !is_on_ground;
        if cast.effect.helps_others() && is_for_other {
            return self.help(state, now, cast);
        }
        if cast.effect.is_for_items() && !is_for_other {
            return self.change_item(state, cast);
        }
        match cast.effect {
            SpellEffect::EnchantLock => return self.enchant_lock(state, now, cast),
            SpellEffect::TieLifestone => return self.tie_to_lifestone(state, cast.target),
            SpellEffect::TieFirstPortal => return self.tie_to_portal(state, now, cast.target, 0),
            SpellEffect::TieSecondPortal => return self.tie_to_portal(state, now, cast.target, 1),
            SpellEffect::RecallLifestone => return self.recall_to_tied_lifestone(state, now),
            SpellEffect::RecallFirstPortal => {
                return self.recall_through_portal(state, now, |ties| ties.portals[0]);
            }
            SpellEffect::RecallSecondPortal => {
                return self.recall_through_portal(state, now, |ties| ties.portals[1]);
            }
            SpellEffect::RecallLastPortal => {
                return self.recall_through_portal(state, now, |ties| ties.last_portal);
            }
            SpellEffect::SummonFirstPortal => return self.summon_tied_portal(state, now, 0),
            SpellEffect::SummonSecondPortal => return self.summon_tied_portal(state, now, 1),
            _ => {}
        }
        let Some(session) = state.sessions.get(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        let traits = &session.details.traits;
        let missing = |vital: usize| traits.max_vitals[vital].saturating_sub(traits.vitals[vital]);
        if matches!(
            cast.effect,
            SpellEffect::RestoreSelf | SpellEffect::RestoreOther
        ) && let Some((vital, name)) = find_vital(cast.spell.vital)
        {
            let restored = state.restore(now, self.character, vital, cast.spell.points(roll()));
            return Landing::Restored(restored.unwrap_or_default(), name);
        }
        if cast.effect == SpellEffect::MoveOwn
            && let Some([(from, from_name), (to, to_name)]) = cast.spell.moves()
        {
            let points = traits.vitals[from];
            let [lost, gained] = cast.spell.moved(points, missing(to));
            // Nobody kills themselves. In ACE, half of the last point is rounded down.
            let [lost, gained] = if from == HEALTH && lost >= points {
                [0, 0]
            } else {
                [lost, gained]
            };
            state.spend(now, self.character, from, lost);
            state.fill(now, self.character, to, gained);
            return Landing::Moved([(lost, from_name), (gained, to_name)]);
        }
        let missing = missing(HEALTH);
        if matches!(
            cast.effect,
            SpellEffect::EnchantSelf | SpellEffect::StrengthenOther
        ) {
            return Landing::Enchanted;
        }
        if cast.effect.dispels() {
            return Landing::Dispels;
        }
        if cast.effect == SpellEffect::Bolt {
            let here = *session.body.position();
            let launched = cast.spell.bolt().map(|bolt| {
                let throw = Throw {
                    by: self.character,
                    target: cast.target,
                    spell: cast.spell.clone(),
                    bolt,
                    skill: cast.skill,
                    boost: cast.boost,
                    blow: cast.blow,
                };
                state.launch(now, &here, Load::Bolt(throw))
            });
            return match launched {
                Some(all) if !all.is_empty() => Landing::Launched(all),
                _ => Landing::Failed(WeenieError::TargetNotAcquired),
            };
        }
        let me = self.character;
        if let Err(refusal) = state.may_attack(me, cast.target) {
            state.refuse_hit(me, cast.target, refusal);
            return Landing::Refused;
        }
        let caster = session.avatar.name.clone();
        let target = state.target(now, cast.target, LOST_HEALTH);
        let Some((target, (health, _))) = target.zip(state.health_of(cast.target)) else {
            return Landing::Failed(WeenieError::TargetNotAcquired);
        };
        if state.is_shielded(cast.target) {
            return Landing::Shielded;
        }
        let is_player = state.sessions.contains_key(&cast.target);
        let is_for_item = cast.effect == SpellEffect::HarmItem;
        if (cast.effect == SpellEffect::EnchantOther || is_for_item)
            && is_player
            && self.find_victim(state, cast.target).is_none()
        {
            return Landing::Failed(WeenieError::TargetNotAcquired);
        }
        state.provoke(cast.target, me, now);
        if is_for_item {
            let defense = target.magic_defense;
            return self.harm_item(state, now, cast, &caster, defense);
        }
        let name = target.name;
        if state.resists(&caster, cast.target, cast.skill, target.magic_defense) {
            return Landing::Resisted(name);
        }
        if cast.effect == SpellEffect::EnchantOther {
            if is_player {
                return Landing::EnchantedOther(name);
            }
            if cast.spell.change().is_curse() {
                // It can replace one that still has a tick due. That can kill the target.
                state.regenerate(now);
            }
            let living = state.monsters.get_mut(cast.target);
            let Some(living) = living.filter(|it| it.is_alive()) else {
                return Landing::Failed(WeenieError::TargetNotAcquired);
            };
            let standing = living.enchant(now, &cast.spell, me);
            return Landing::Weakened(name, standing);
        }
        let blow = Blow {
            by: me,
            name: &caster,
            kind: LOST_HEALTH,
            is_critical: false,
        };
        let spell = &cast.spell.name;
        let [points, gained] = state.drawn(roll(), me, cast, [health, missing]);
        if cast.effect == SpellEffect::Harm {
            let (taken, kill) = state.strike_with_magic(now, cast.target, points, &blow, |taken| {
                let text = format!(
                    "{caster} casts {spell} and drains {} of your health.",
                    count(taken)
                );
                (taken > 0).then_some(text)
            });
            return Landing::Harmed(name, taken, kill);
        }
        let (_, kill) = state.strike_with_magic(now, cast.target, points, &blow, |taken| {
            let lost = count(taken);
            let text = format!("You lose {lost} of health due to {caster} casting {spell} on you");
            (taken > 0).then_some(text)
        });
        let gained = state.restore(now, me, HEALTH, gained).unwrap_or(0);
        Landing::Drained(name, gained, kill)
    }
}

impl Presence {
    fn tie_to_lifestone(&self, state: &mut State, lifestone: u32) -> Landing {
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        let ties = Ties {
            lifestone: Some(lifestone),
            ..session.body.ties()
        };
        session.body.set_ties(ties);
        Landing::Tied(WeenieError::YouSuccessfullyLinkWithLifestone)
    }

    /// Tie the caster to a portal, as the first or the second one. As in ACE
    /// (`HandleCastSpell_PortalLink` in `WorldObject_Magic.cs`), only those can tie to it who
    /// could go through it now, and not soon after a fight with another player. ACE also refuses
    /// them for a moment after they went through any portal.
    ///
    /// TODO: This and the next one don't check the quest of a portal. The only one that has a
    /// quest doesn't let anyone tie to it.
    fn tie_to_portal(&self, state: &mut State, now: f64, portal: u32, which: usize) -> Landing {
        let here = state.sessions.get(&self.character);
        let here = here.map(|it| *it.body.position());
        let portal = here.and_then(|here| self.portal_in_sight(state, &here, portal));
        let Some(portal) = portal else {
            return Landing::Failed(WeenieError::TargetNotAcquired);
        };
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        if session.cannot_escape(now) {
            return Landing::Useless(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        if let Some(reason) = portal.refuses(session.member.level) {
            return Landing::Useless(reason);
        }
        if !portal.can_be_recalled() {
            return Landing::Useless(WeenieError::YouCannotLinkToThatPortal);
        }
        let mut ties = session.body.ties();
        ties.portals[which] = Some(portal.lasting_class());
        session.body.set_ties(ties);
        Landing::Tied(WeenieError::YouSuccessfullyLinkWithPortal)
    }

    /// Whether the caster can go through the portal with the class that `which` finds in their
    /// ties, and where it leads. The order of the reasons is ACE's, as above.
    fn recall_through_portal(
        &self,
        state: &State,
        now: f64,
        which: impl FnOnce(Ties) -> Option<u32>,
    ) -> Landing {
        let Some(session) = state.sessions.get(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        if session.cannot_escape(now) {
            return Landing::Useless(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        let Some(class) = which(session.body.ties()) else {
            return Landing::Useless(WeenieError::YouMustLinkToPortalToRecall);
        };
        // The operator can have removed or changed it since.
        let portal = self.world.portals.of_class(class);
        let Some(portal) = portal.filter(|it| it.can_be_recalled()) else {
            return Landing::Useless(WeenieError::YouCannotRecallPortal);
        };
        match portal.refuses(session.member.level) {
            Some(reason) => Landing::Useless(reason),
            None => Landing::Recalls(portal.destination),
        }
    }

    /// Whether the caster can summon the portal of this tie. The order of the reasons is ACE's
    /// (`HandleCastSpell_PortalSummon`). As there and in retail, a tie to a gateway will do.
    fn summon_tied_portal(&self, state: &State, now: f64, which: usize) -> Landing {
        let Some(session) = state.sessions.get(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        if session.cannot_escape(now) {
            return Landing::Useless(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        let Some(class) = session.body.ties().portals[which] else {
            return Landing::Useless(WeenieError::YouMustLinkToPortalToSummonIt);
        };
        // The operator can have removed or changed it since.
        let portal = self.world.portals.of_class(class);
        let Some(portal) = portal.filter(|it| it.can_be_summoned()) else {
            return Landing::Useless(WeenieError::YouCannotSummonPortal);
        };
        match portal.refuses(session.member.level) {
            Some(reason) => Landing::Useless(reason),
            None => Landing::Summons(portal.clone()),
        }
    }

    /// Whether the caster can go to the lifestone that they're tied to, and where that is. As in
    /// ACE (`HandleCastSpell_PortalRecall` in `WorldObject_Magic.cs`), a fight with another
    /// player comes first. Here, `/lifestone` and the other recalls are refused after one, too.
    fn recall_to_tied_lifestone(&self, state: &State, now: f64) -> Landing {
        let Some(session) = state.sessions.get(&self.character) else {
            return Landing::Failed(WeenieError::ActionCancelled);
        };
        if session.cannot_escape(now) {
            return Landing::Useless(WeenieError::YouHaveBeenInPKBattleTooRecently);
        }
        let tied = session.body.ties().lifestone;
        // The operator can have removed it since.
        match tied.and_then(|id| self.world.lifestone(id)) {
            Some(lifestone) => Landing::Recalls(lifestone.arrival()),
            None => Landing::Useless(WeenieError::YouMustLinkToLifestoneToRecall),
        }
    }

    /// A helpful spell gets to another player, or a monster. Nobody resists those, apart from
    /// dispels.
    fn help(&self, state: &mut State, now: f64, cast: &Cast) -> Landing {
        let me = self.character;
        let gone = Landing::Failed(WeenieError::TargetNotAcquired);
        let Some(caster) = state.sessions.get(&me) else {
            return gone;
        };
        let name = caster.avatar.name.clone();
        let status = caster.avatar.killer_status;
        if let Some(monster) = state.monsters.living(cast.target) {
            // In 11 captured casts, players read that at the end. ACE refuses to cast it.
            let refused = Fight::Refused {
                error: WeenieErrorWithString::YouFailToAffectWithBeneficialSpells,
                name: monster.name.clone(),
            };
            if let Some(caster) = state.sessions.get_mut(&me) {
                caster.tell_own(refused);
            }
            return Landing::Refused;
        }
        let Some(target) = self.find_patient(state, cast.target) else {
            return gone;
        };
        let target_name = target.avatar.name.clone();
        let there = *target.body.position();
        if let Err(mismatch) = status.may_help(target.avatar.killer_status) {
            state.refuse_hit(me, cast.target, fights::Refusal::Mismatch(mismatch));
            return Landing::Refused;
        }
        if cast.effect == SpellEffect::StrengthenOther {
            return Landing::EnchantedOther(target_name);
        }
        if cast.effect == SpellEffect::DispelOther {
            // The client's table says that this can be resisted, and in ACE it is
            // (`TryResistSpell` in `WorldObject_Magic.cs`). None of 8 was in the captures.
            let defense = target.details.traits.magic_defense;
            return match state.resists(&name, cast.target, cast.skill, defense) {
                true => Landing::Resisted(target_name),
                false => Landing::DispelsOther(target_name),
            };
        }
        if cast.effect == SpellEffect::EnchantArmor {
            if target.has_shield() {
                return Landing::Protects;
            }
            state.tell_nothing_fits(me, cast.target);
            return Landing::Refused;
        }
        let Some((vital, vital_name)) = find_vital(cast.spell.vital) else {
            return gone;
        };
        let points = state.restore(now, cast.target, vital, cast.spell.points(roll()));
        let points = points.unwrap_or_default();
        let (script, speed) = (cast.spell.script as i32, cast.spell.intensity());
        let seen = effect(cast.target, script, speed);
        state.show_fight(&there, Some(me), &seen);
        // Players also read that they got nothing: 772 times in the captures.
        let text = format!(
            "{name} casts {} and restores {} of your {vital_name}.",
            cast.spell.name,
            count(points)
        );
        state.tell_target(cast.target, text);
        Landing::Helped(target_name, points, vital_name)
    }

    /// Cast a spell on an item of the caster or on the ground, or on all that the caster wears. As
    /// in ACE, only what they wear can resist a harmful one, with their own Magic Defense.
    fn change_item(&self, state: &mut State, cast: &Cast) -> Landing {
        let me = self.character;
        let Some(session) = state.sessions.get(&me) else {
            return Landing::Failed(WeenieError::TargetNotAcquired);
        };
        let name = session.avatar.name.clone();
        let defense = session.details.traits.magic_defense;
        match &cast.worn {
            Some(item)
                if cast.effect == SpellEffect::HarmItem
                    && state.resists(&name, me, cast.skill, defense) =>
            {
                Landing::ItemResisted(cast.target, item.clone())
            }
            _ => Landing::Protects,
        }
    }

    /// Make something worse that someone has in their hands. In the captures, the items themselves
    /// resisted, by the texts. That it goes by the Magic Defense of whoever holds them is from
    /// ACE (`TryCastItemEnchantment_WithRedirects` in `WorldObject_Magic.cs`), and so is which item it
    /// is. ACE also lets those resist who hold nothing for it.
    fn harm_item(
        &self,
        state: &mut State,
        now: f64,
        cast: &Cast,
        caster: &str,
        defense: u32,
    ) -> Landing {
        let target = cast.target;
        let Some((item, name)) = state.item_for(cast) else {
            state.tell_nothing_fits(self.character, target);
            return Landing::Refused;
        };
        if state.resists(caster, target, cast.skill, defense) {
            // The others hear it too, see `cast`.
            if let Some(session) = state.sessions.get_mut(&target) {
                session.tell_own(Fight::SoundOfItem(item, Sound::ResistSpell));
            }
            return Landing::ItemResisted(item, name);
        }
        if state.sessions.contains_key(&target) {
            return Landing::HarmsItem(item);
        }
        let living = state.monsters.get_mut(target);
        match living.and_then(|it| it.enchant_weapon(now, &cast.spell, self.character)) {
            Some(standing) => Landing::WeakenedItem(item, name, standing),
            None => Landing::Failed(WeenieError::TargetNotAcquired),
        }
    }

    /// How long the other player whom a lasting spell is for has been played, in seconds and
    /// parts of them, if the spell can still work.
    pub(crate) fn age_of_target(&self, now: f64, spell: &SpellRecord, target: u32) -> Option<f64> {
        let state = self.world()?;
        // A death has to be stored first, as that ends all spells.
        let earned = state.earned.get(&target);
        if earned.is_some_and(Earned::has_died) {
            return None;
        }
        let caster = state.sessions.get(&self.character)?;
        let patient = match spell.bolt() {
            // It has hit already, wherever the caster is by now.
            Some(_) => {
                let victim = state.sessions.get(&target);
                victim.filter(|it| it.can_be_harmed())?
            }
            None if spell.helps_others() => self.find_patient(&state, target)?,
            None => self.find_victim(&state, target)?,
        };
        if spell.helps_others() {
            let status = patient.avatar.killer_status;
            caster.avatar.killer_status.may_help(status).ok()?;
        } else {
            state.may_attack(self.character, target).ok()?;
        }
        patient.details.exact_age(now)
    }

    /// A lasting spell on another player is stored now, with these stats. It works, and
    /// everyone else near sees it.
    pub(crate) fn enchant_other(
        &self,
        now: f64,
        (spell, target): (&SpellRecord, u32),
        stats: &CharacterStats,
        mut enchantment: Enchantment,
        text: String,
    ) {
        let Some(mut state) = self.world() else {
            return;
        };
        if enchantment.change.is_curse() {
            // It can replace one that still has a tick due. That can kill the target, which ends all
            // of them.
            state.regenerate(now);
            let has_died = |earned: &Earned| earned.has_died();
            if state.earned.get(&target).is_some_and(has_died) {
                return;
            }
            // Storing it took some time, in which it didn't have any ticks yet.
            let mut stats = stats.clone();
            let session = state.sessions.get(&target);
            if let Some(age) = session.and_then(|it| it.details.exact_age(now)) {
                enchantment = stats.enchantments.begin_curse(&enchantment, age);
            }
            state.set_stats(now, target, &stats);
        } else {
            state.set_stats(now, target, stats);
        }
        if !spell.helps_others() {
            state.note_harm(now, self.character, target);
        }
        let Some(there) = state.place_of(target) else {
            return;
        };
        // Those that fly have none.
        if spell.script != 0 {
            let seen = effect(target, spell.script as i32, spell.intensity());
            state.show_fight(&there, Some(self.character), &seen);
        }
        if let Some(session) = state.sessions.get_mut(&target) {
            session.tell_own(Fight::Enchanted(enchantment));
        }
        state.tell_target(target, text);
    }

    /// Spells on another player were dispelled, and that's stored now, with these stats. Their
    /// client hears about that before it sees the effect.
    pub(crate) fn dispel_other(
        &self,
        now: f64,
        cast: &Cast,
        stats: &CharacterStats,
        ended: Vec<(u16, u16)>,
        text: String,
    ) {
        let Some(mut state) = self.world() else {
            return;
        };
        state.set_stats(now, cast.target, stats);
        if let Some(target) = state.sessions.get_mut(&cast.target)
            && !ended.is_empty()
        {
            target.tell_own(Fight::Dispelled(ended));
        }
        state.tell_target(cast.target, text);
        if let Some(there) = state.place_of(cast.target) {
            let (script, speed) = (cast.spell.script as i32, cast.spell.intensity());
            let seen = effect(cast.target, script, speed);
            state.show_fight(&there, Some(self.character), &seen);
        }
    }
}

impl Presence {
    /// Who in sight has this item in their hands, and what it is.
    pub(crate) fn holder_of(&self, item: u32) -> Option<(u32, Arc<Definition>)> {
        let state = self.world()?;
        let here = *state.sessions.get(&self.character)?.body.position();
        if let Some((holder, stack)) = self.held_in_sight(&state.sessions, &here, item) {
            return Some((holder.avatar.id, stack.definition.clone()));
        }
        let held = self.in_a_monsters_hand(&state, &here, item)?;
        Some((held.by, held.item.stack.definition))
    }

    /// A spell works on an item on the ground now, as everyone near sees.
    pub(crate) fn show_on_ground(&self, cast: &Cast, there: &Position) {
        if let Some(mut state) = self.world() {
            let seen = effect(
                cast.target,
                cast.spell.script as i32,
                cast.spell.intensity(),
            );
            state.show_fight(there, Some(self.character), &seen);
        }
    }

    /// A spell works on these items of `owner` now: see `enchant_items`. Everyone near sees that
    /// on those in a hand. If the owner is someone else, they see it too, and read these texts.
    pub(crate) fn show_protected(
        &self,
        now: f64,
        cast: &Cast,
        owner: u32,
        items: &[(u32, String)],
    ) {
        let Some(mut state) = self.world() else {
            return;
        };
        let (script, speed) = (cast.spell.script as i32, cast.spell.intensity());
        let Some(session) = state.sessions.get(&owner) else {
            return;
        };
        let there = *session.body.position();
        let held = session.still_held().iter().map(|item| item.id);
        let held: Vec<u32> = held
            .filter(|id| items.iter().any(|it| it.0 == *id))
            .collect();
        for item in held {
            let seen = effect(item, script, speed);
            state.show_fight(&there, Some(self.character), &seen);
        }
        if owner == self.character {
            return;
        }
        if !cast.effect.helps_others() {
            state.note_harm(now, self.character, owner);
        }
        for (item, text) in items {
            if let Some(session) = state.sessions.get_mut(&owner) {
                session.tell_own(Fight::EffectOnItem {
                    item: *item,
                    script,
                    speed,
                });
            }
            state.tell_target(owner, text.clone());
        }
    }
}

impl State {
    /// What a spell for items works on that's cast on whoever holds it, and its name. As in ACE,
    /// that's the item that the caster selected, or else the weapon in the right hand comes first.
    fn item_for(&self, cast: &Cast) -> Option<(u32, String)> {
        let holder = cast.target;
        let session = self.sessions.get(&holder);
        let held = session.into_iter().flat_map(Session::still_held);
        let monster = self.monsters.get(holder);
        let bow = monster.and_then(|it| it.archer.as_ref()).map(Archer::bow);
        let fit = held
            .chain(bow)
            .filter(|item| cast.held.is_none_or(|id| id == item.id))
            .filter(|item| cast.spell.fits(&item.stack.definition));
        let item = fit.min_by_key(|item| item.is_second_weapon())?;
        Some((item.id, item.stack.definition.name.clone()))
    }

    /// How much health a spell takes from its target, whose cloak may save some of that, and how much
    /// the caster gets. `vitals` are the target's health and how much the caster's lacks. A cloak helps
    /// if the roll is low enough.
    fn drawn(&mut self, roll_of_cloak: f64, me: u32, cast: &Cast, vitals: [u32; 2]) -> [u32; 2] {
        let [health, missing] = vitals;
        let [whole, gained] = match cast.effect {
            SpellEffect::Harm => [cast.spell.points(roll()), 0],
            _ => cast.spell.moved(health, missing),
        };
        let damage = (whole, whole);
        let points = self.soften_by(roll_of_cloak, Harm::Spell, me, cast.target, damage);
        [points, cloaks::scaled(gained, points, whole)]
    }

    /// See whether the target resists a spell of someone with this name. If that's a
    /// player, they read it. The chance is the same as in melee: ACE's
    /// `MagicDefenseCheck` in `WorldObject_Magic.cs`.
    pub(super) fn resists(&mut self, caster: &str, target: u32, skill: u32, defense: u32) -> bool {
        let resists = roll() >= hit_chance(skill, defense);
        if resists {
            self.tell_target(target, format!("You resist the spell cast by {caster}"));
        }
        resists
    }

    /// Take this much health from a monster or a player with a spell. A player reads
    /// `text` about what they lost, unless that kills them. Like the caster, they read nothing about
    /// a drain that did nothing. Returns how much it was, and
    /// what the caster reads if it's fatal.
    pub(super) fn strike_with_magic(
        &mut self,
        now: f64,
        target: u32,
        points: u32,
        blow: &Blow,
        text: impl FnOnce(u32) -> Option<String>,
    ) -> (u32, Option<Kill>) {
        if !self.sessions.contains_key(&target) {
            let name = self.monsters.living(target).map(|it| it.name.clone());
            let hurt = self.hurt_monster(now, blow.by, target, points);
            let name = name.filter(|_| hurt.is_fatal);
            let kill = name.map(|it| describe_kill(&it, blow.kind, blow.is_critical, roll()));
            return (hurt.taken, kill);
        }
        let hurt = self.hurt_player(now, target, points, blow);
        if hurt.is_fatal {
            // The caster reads about the spell first.
            let caster = self.sessions.get_mut(&blow.by);
            return (hurt.taken, caster.and_then(Session::take_kill));
        }
        if let Some(session) = self.sessions.get_mut(&target) {
            let health = session.details.traits.vitals[HEALTH];
            session.tell_own(Fight::OwnVital(HEALTH, health));
        }
        if let Some(text) = text(hurt.taken) {
            self.tell_target(target, text);
        }
        (hurt.taken, None)
    }

    /// A spell that harms another player is stored now, which counts as a fight.
    fn note_harm(&mut self, now: f64, by: u32, target: u32) {
        self.note_fight(now, by, target);
        // Either can have died while the store took its time, and then doesn't have to wait.
        for id in [by, target] {
            let has_died = self.earned.get(&id).is_some_and(Earned::has_died);
            if let Some(session) = self.sessions.get_mut(&id)
                && has_died
            {
                session.fought_at = None;
            }
        }
    }

    /// Tell the caster and the target that the spell is for an item that the target doesn't have
    /// in its hands. In the captures, casters got the first error 707 times, and targets the
    /// second one 1,749 times. Most of these came without words, perhaps from weapons that cast by
    /// themselves. ACE never sends either: both read a text there.
    fn tell_nothing_fits(&mut self, by: u32, target: u32) {
        for (id, other, error) in [
            (by, target, WeenieErrorWithString::HasNoSpellTargets),
            (
                target,
                by,
                WeenieErrorWithString::YouHaveNoTargetsForSpellOf,
            ),
        ] {
            let player = self.sessions.get(&other).map(|it| &it.avatar.name);
            let monster = || Some(&self.monsters.living(other)?.name);
            if let Some(name) = player.or_else(monster).cloned()
                && let Some(session) = self.sessions.get_mut(&id)
                && session.fights.len() < MAX_WAITING
            {
                session.tell_own(Fight::Refused { error, name });
            }
        }
    }

    /// Someone with a lot of news waiting misses it.
    pub(super) fn tell_target(&mut self, target: u32, text: String) {
        if let Some(session) = self.sessions.get_mut(&target)
            && session.fights.len() < MAX_WAITING
        {
            session.tell_own(Fight::Magic(text));
        }
    }
}

pub(crate) fn count(points: u32) -> String {
    match points {
        1 => "1 point".into(),
        _ => format!("{points} points"),
    }
}

pub(super) fn effect(on: u32, script: i32, speed: f32) -> Fight {
    Fight::Effect { on, script, speed }
}

impl Session {
    fn has_shield(&self) -> bool {
        self.armor.values().any(|armor| armor.is_shield)
    }

    /// What the player would read next about whom they killed last.
    fn take_kill(&mut self) -> Option<Kill> {
        let is_kill = |fight: &Fight| matches!(fight, Fight::Killed(_));
        let index = self.fights.iter().rposition(is_kill)?;
        match self.fights.remove(index) {
            Fight::Killed(text) => Some(text),
            _ => None,
        }
    }

    /// Whether the character stayed ready since it began to cast. They may have put the wand
    /// away, even if they took it again.
    fn is_still_casting(&self) -> bool {
        !self.left_magic && self.body.state().motion.stance == Stance::Magic
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::fellowship::Fellow;
    use crate::items::definitions::PLAIN_CLOAK;
    use crate::spells::temporary;
    use crate::store::{FIRST_CHARACTER_ID, Played};

    /// It's 100 less between players. Whoever drains health doesn't gain what the cloak saved.
    #[test]
    fn a_cloak_takes_from_spells_that_take_health() {
        const ARI: u32 = FIRST_CHARACTER_ID;
        let world = Arc::new(World::new());
        let stats = CharacterStats::new();
        let fellow = Fellow::new(ARI, "Ari", &stats);
        let setup = CharacterSetup::default();
        let ari = world.enter(0.0, fellow, setup, "a".into(), stats, Played::default());
        ari.wear_cloak(PLAIN_CLOAK, 5);
        // Harm Other I, and Drain Health Other I
        for (effect, most, [whole, saved]) in [
            (SpellEffect::Harm, 180, [[180, 0], [80, 0]]),
            (SpellEffect::DrainHealth, 180, [[180, 90], [80, 40]]),
        ] {
            let known = temporary().into_iter();
            let spell = known.into_iter().find(|it| it.effect == effect as u32);
            let spell = SpellRecord {
                least: most,
                most,
                share: 1.0,
                returns: 0.5,
                ..spell.unwrap()
            };
            let cast = Cast {
                source: None,
                spell,
                effect,
                pose: Pose::EATING,
                power_ups: Vec::new(),
                target: ARI,
                held: None,
                is_on_own_item: false,
                worn: None,
                skill: 0,
                boost: 1.0,
                blow: 1.0,
                fizzles: false,
                mana: 0,
                mana_if_fizzled: 0,
            };
            let mut state = world.lock();
            let mut drawn = |roll| state.drawn(roll, ARI + 1, &cast, [1000, 1000]);
            assert_eq!(drawn(0.9), whole);
            assert_eq!(drawn(0.0), saved);
        }
    }
}
