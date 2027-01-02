//! Fights of players with monsters and with each other: who swings when, and what that
//! does.
//!
//! The server decides everything about an attack but its target, height and power.
//! Nothing here runs by itself: `State::go_on_fighting` does what's due, and there's
//! nothing to do for players who don't attack.

use std::collections::BTreeMap;

use asheron_rs::enums::{
    AttackHeight, CombatMode, Command, DamageLocation, DamageType, EquipMask, ItemType,
    ParentLocation, Sound, WeenieError, WeenieErrorWithString,
};

use super::charges::{Charge, Failure};
use super::chases::Course;
use super::errands::Manner;
use super::examine::roll;
use super::flights::Flying;
use super::foes::Hit;
use super::healing::STAMINA;
use super::holding::SeenHeld;
use super::monsters::share;
use super::player_deaths::{Blow, Fall};
use super::view::Shown;
use super::waits::LogOff;
use super::{Presence, Seen, Session, State, fixtures, ground};
use crate::armor::{Armor, hit_sound};
use crate::bolts::{Bolt, HUMAN};
use crate::bows::Launcher;
use crate::combat::{
    CRITICAL_CHANCE, Damage, Hand, MASTERY, NETHER, PUNCHES, REFILL_WITH_TWO_WEAPONS, UNARMED,
    UNARMED_TIME, USUAL_BLOW, armor_factor, blood, cry, free_defense_chance, hit_chance,
    hit_location, natural_resistance, points, points_by_player, rating_factor, stamina_cost,
    strength_factor, swing, swing_damage, swing_speed, whole_damage,
};
use crate::deaths::describe_kill;
use crate::enchantments::Enchantment;
use crate::items::{Item, Weapon, hand};
use crate::killers::{KillerStatus, Mismatch};
use crate::movement::{Forward, Position, Sequences, Snapshot, Stance};
use crate::skills::{
    COORDINATION, DUAL_WIELD, ENDURANCE, FINESSE_WEAPONS, MAGIC_DEFENSE, MELEE_DEFENSE,
    MISSILE_DEFENSE, QUICKNESS, STRENGTH, TWO_HANDED,
};
use crate::vitae::Toll;

/// How much of others' fights can wait for a player. They miss the rest.
pub(super) const MAX_WAITING: usize = 64;
/// Longer than any swing or pause. What's further ahead is from before the clock
/// was set back.
const LONGEST: f64 = 12.0;
/// How far back something can have been due and still count from then. The pace
/// doesn't depend on how often a host calls `World::expire`, but after a longer
/// pause, nobody catches up on swings.
const CATCH_UP: f64 = 1.0;

/// How much space there can be between an attacker and someone else whom a strike at the
/// target also hits (`CleaveCylRange` in ACE's `Creature_Melee.cs`).
const CLEAVING_RANGE: f64 = 2.0;

/// How often a player hears about the health of what they selected. In
/// the captures and in ACE (`HandleTargetVitals` in `Player_Vitals.cs`), it was
/// about this often. Both also sent it if it was still the same.
const HEALTH_INTERVAL: f64 = 5.0;

/// The monster or player that a player selected.
#[derive(Debug)]
pub(super) struct Watched {
    pub(super) target: u32,
    /// The health that the player was told about.
    told: u32,
    next_at: f64,
}

impl Watched {
    pub(super) fn new(now: f64, target: u32, told: u32) -> Self {
        Self {
            target,
            told,
            next_at: now + HEALTH_INTERVAL,
        }
    }

    /// Whether it's time to look again. Also if the clock was set back.
    fn is_due(&self, now: f64) -> bool {
        self.next_at <= now || self.next_at > now + HEALTH_INTERVAL
    }
}

/// The monsters that a client was told about, what these hold, and the NPCs.
type SeenCreatures<'a> = (
    &'a BTreeMap<u32, Shown>,
    &'a BTreeMap<u32, SeenHeld>,
    &'a BTreeMap<u32, Shown>,
);

/// Something that a client is told about a fight.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Fight {
    /// The player's own character is ready to fight or not, as the server decided.
    Stance {
        state: Snapshot,
        /// Whether that isn't what the client asked for.
        is_forced: bool,
    },
    /// The player's character has the next of these arrows ready to shoot, or doesn't
    /// anymore.
    Nocked(u32),
    Unnocked(u32),
    /// They threw one of this stack, and don't have the next one in the hand yet.
    HandEmptied(u32),
    HandFilled(u32),
    /// The player's character has no arrows for its bow.
    OutOfArrows,
    /// Someone has to get closer to their target. That doesn't have to be for a
    /// fight: see `errands`.
    Approach {
        by: u32,
        state: Snapshot,
        target: u32,
        at: Position,
        manner: Manner,
    },
    /// Someone turns to the target of a spell or a shot.
    Turn {
        by: u32,
        state: Snapshot,
        target: u32,
    },
    /// An NPC that isn't a vendor turns to a player who uses it or gives it something.
    Faces {
        npc: u32,
        state: Snapshot,
        target: u32,
    },
    /// Someone says the words of a spell.
    Words {
        by: u32,
        name: String,
        text: String,
    },
    /// The cloak of someone near casts a spell, and everyone reads this.
    Weaves {
        by: u32,
        text: String,
    },
    /// A spell has this effect on something or someone.
    Effect {
        on: u32,
        script: i32,
        speed: f32,
    },
    /// The same, on one of the player's own items.
    EffectOnItem {
        item: u32,
        script: i32,
        speed: f32,
    },
    /// A sound from one of the player's own items.
    SoundOfItem(u32, Sound),
    Swing(Strike),
    /// A monster swings at a player.
    MonsterSwing(Strike),
    /// A monster or a vendor begins to cast a spell, or to aim.
    Casts {
        monster: u32,
        state: Snapshot,
    },
    /// A monster gets ready to fight, puts an arrow on its bow, or did something and stands
    /// again, as vendors do.
    Roused {
        monster: u32,
        state: Snapshot,
    },
    /// A calm monster or an NPC makes a gesture.
    Gesture {
        monster: u32,
        state: Snapshot,
        command: Command,
    },
    /// A calm monster or a vendor turns to this many degrees clockwise from north.
    Turned {
        monster: u32,
        state: Snapshot,
        degrees: f32,
    },
    /// A monster starts to run after a player, to go home, or to stroll.
    SetOut {
        monster: u32,
        state: Snapshot,
        course: Course,
    },
    /// This is where a monster on its way is now.
    OnItsWay {
        monster: u32,
        state: Snapshot,
    },
    /// A monster has nobody left to fight.
    Calmed {
        monster: u32,
        state: Snapshot,
    },
    /// The player's character swings again by itself.
    Began,
    Hit {
        name: String,
        kind: DamageType,
        damage: u32,
        /// How much that is of the target's health, from 0 to 1.
        share: f64,
        is_critical: bool,
    },
    /// The player killed something, and reads this instead of what they'd read about the
    /// hit.
    Killed(String),
    /// A monster falls down and dies.
    Died {
        monster: u32,
        state: Snapshot,
    },
    Missed(String),
    /// A monster or another player hit the player.
    Hurt {
        attacker: String,
        kind: DamageType,
        damage: u32,
        /// As in `Hit`
        share: f64,
        is_critical: bool,
        location: DamageLocation,
        /// How much the player has left.
        health: u32,
    },
    /// The player can't attack this other player, or the other way around.
    Refused {
        error: WeenieErrorWithString,
        name: String,
    },
    /// The player's character stood frozen for long enough, and logs off now.
    LogsOff(LogOff),
    /// The player's character died.
    Fell(Fall),
    /// Dying made the player's character weaker.
    Weakened(Toll),
    /// The player isn't a player killer anymore, or is one again, as another one killed
    /// them. The number is that of the change.
    Became {
        status: KillerStatus,
        number: u8,
        reason: WeenieError,
    },
    /// A player killed a Player Killer. Everyone in the world reads that.
    Defeat(String),
    /// A player died. Everyone near reads that, and they do too.
    PlayerDied {
        message: String,
        killed: u32,
        killer: u32,
    },
    /// The lifestone protected this player from an attack.
    Shielded(u32),
    /// The lifestone doesn't protect the player anymore, maybe because of what they did.
    Unprotected {
        by_acting: bool,
    },
    /// The player evaded the attack of this monster or player.
    Evaded(String),
    /// How much the player's character has of a vital: its place in `Traits::vitals`, and
    /// the value.
    OwnVital(usize, u32),
    /// The player's character has no stamina left.
    Exhausted,
    /// Another player with this name used a healing kit on the player, for this much
    /// health, or in vain.
    Healed {
        healer: String,
        amount: Option<u32>,
    },
    /// The player's swing is over, or didn't happen for this reason.
    Done(Option<WeenieError>),
    /// Something was hit. Everyone near sees that.
    Struck {
        target: u32,
        height: AttackHeight,
        /// Whether the attacker is to its right, and whether they're in front of it.
        side: [bool; 2],
        /// What it sounds like.
        sound: Sound,
        /// How fast the blood plays. Without any, there are sparks.
        blood: Option<f32>,
        /// The kind of damage, and how loud the target cries out, if it does.
        wound: Option<(DamageType, f32)>,
    },
    /// How much health what the player selected has, from 0 to 1.
    Health {
        target: u32,
        share: f32,
    },
    /// Another player's spell works on the player's character from now on.
    Enchanted(Enchantment),
    /// These spells on the character were dispelled. Each has a layer.
    Dispelled(Vec<(u16, u16)>),
    /// The caster or the target reads this about a spell.
    Magic(String),
    /// Someone threw a bolt or shot an arrow.
    Launched(Flying),
    /// This bolt hit something, and its effects are this strong. It's gone a while later.
    Burst(u32, &'static Bolt, f32),
    BurntOut(u32),
    /// This arrow got to where it hits something or not. It's gone right after.
    Landed(u32),
    /// The client is told why something doesn't work.
    Error(WeenieError),
    /// Someone near makes a sound, such as when they eat.
    Sound {
        by: u32,
        sound: Sound,
    },
}

/// Someone swings at something.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Strike {
    pub(crate) by: u32,
    pub(crate) target: u32,
    pub(crate) command: Command,
    pub(crate) speed: f32,
    pub(crate) state: Snapshot,
    /// Whether they stay with the target for a moment.
    pub(crate) clings: bool,
}

impl Fight {
    /// Whether to tell the player `me` about this at `now`. That's part of what they
    /// know about whoever swings. Their client can't do anything with what happens to
    /// those that it has dropped.
    pub(super) fn is_seen_by(
        &self,
        me: u32,
        now: f64,
        seen: &mut BTreeMap<u32, Seen>,
        (monsters, in_monsters_hands, npcs): SeenCreatures,
        fixtures: &BTreeMap<u32, fixtures::Seen>,
        lying: &BTreeMap<u32, ground::Seen>,
    ) -> bool {
        let knows = |shown: Option<&Shown>| shown.is_some_and(|it| !it.is_forgotten(now));
        let is_with_monster = |item: &u32| {
            let mut held = in_monsters_hands.iter();
            held.any(|(by, held)| held.contains_key(item) && knows(monsters.get(by)))
        };
        match self {
            Self::Struck { target, .. }
            | Self::Health { target, .. }
            | Self::Words { by: target, .. }
            | Self::Weaves { by: target, .. }
            | Self::Effect { on: target, .. }
            | Self::Shielded(target) => {
                let sees = |seen: &Seen| seen.gone_at.is_none() && knows(seen.shown.as_ref());
                *target == me
                    || knows(monsters.get(target))
                    // Spells on locks
                    || knows(fixtures.get(target).map(fixtures::Seen::shown))
                    || seen.get(target).is_some_and(sees)
                    // Spells on what lies on the ground
                    || knows(lying.get(target).map(ground::Seen::shown))
                    // Spells on what someone holds
                    || matches!(self, Self::Effect { .. })
                        && (is_with_monster(target)
                            || seen.values().any(|it| sees(it) && it.held.contains_key(target)))
            }
            // Their client still has whoever was just teleported away. They hear what someone who
            // died loses, for example.
            Self::Sound { by, .. } => {
                let hears = |seen: &Seen| seen.gone_at.is_some() || knows(seen.shown.as_ref());
                *by == me
                    || knows(monsters.get(by))
                    || knows(fixtures.get(by).map(fixtures::Seen::shown))
                    || seen.get(by).is_some_and(hears)
                    // What someone holds resisted a spell.
                    || is_with_monster(by)
                    || seen.values().any(|it| hears(it) && it.held.contains_key(by))
            }
            Self::MonsterSwing(Strike { by: monster, .. })
            | Self::Casts { monster, .. }
            | Self::Roused { monster, .. }
            | Self::Gesture { monster, .. }
            | Self::Turned { monster, .. }
            | Self::Faces { npc: monster, .. }
            | Self::SetOut { monster, .. }
            | Self::OnItsWay { monster, .. }
            | Self::Calmed { monster, .. }
            | Self::Died { monster, .. } => knows(monsters.get(monster).or(npcs.get(monster))),
            Self::Turn { by, .. } if monsters.contains_key(by) => knows(monsters.get(by)),
            Self::Turn { by, .. } if npcs.contains_key(by) => knows(npcs.get(by)),
            Self::Swing(Strike { by, state, .. })
            | Self::Approach { by, state, .. }
            | Self::Turn { by, state, .. }
                if *by != me =>
            {
                let Some(seen) = seen.get_mut(by) else {
                    return false;
                };
                let new = state.sequences;
                let ahead = new.movement.wrapping_sub(seen.told.movement);
                // Otherwise it's from before they came into sight.
                let is_news = (1..0x8000).contains(&ahead)
                    && seen.gone_at.is_none()
                    && knows(seen.shown.as_ref());
                if is_news {
                    seen.told = Sequences {
                        look: seen.told.look,
                        ..new
                    };
                }
                is_news
            }
            _ => true,
        }
    }

    /// Number a monster's swing or gesture for one client, which was told about this many
    /// of each monster. Clients only show those with a higher number than the last one. Monsters can stand around for as long as the server runs, and
    /// clients don't show someone new with a number over 0x3FFF: see
    /// `emotes::Gestures`.
    pub(super) fn counted(mut self, gestures: &mut BTreeMap<u32, u16>) -> Self {
        let (monster, state) = match &mut self {
            Self::MonsterSwing(strike) => (strike.by, &mut strike.state),
            Self::Gesture { monster, state, .. } => (*monster, state),
            _ => return self,
        };
        let count = gestures.entry(monster).or_default();
        *count = count.wrapping_add(1);
        state.sequences.gestures = *count;
        self
    }
}

/// Why someone can't attack someone now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Refusal {
    /// One of them isn't there, or dead, or can't fight the other at all.
    Impossible,
    /// They're players of different kinds.
    Mismatch(Mismatch),
}

/// Whom a player hits.
pub(super) struct Target {
    pub(super) name: String,
    pub(super) place: Position,
    /// How tall it is, in meters.
    pub(super) height: f32,
    melee_defense: u32,
    missile_defense: u32,
    pub(super) magic_defense: u32,
    armor: f32,
    pub(super) resistance: f32,
    pub(super) max_health: u32,
}

/// What a player asked for.
#[derive(Clone, Debug)]
pub(super) struct Order {
    pub(super) target: u32,
    pub(super) height: AttackHeight,
    /// How much of the power bar, or of the accuracy bar with a bow.
    pub(super) power: f32,
}

/// An attack by a player or a monster that hits or not now.
#[derive(Clone)]
pub(super) struct Attempt {
    pub(super) by: u32,
    pub(super) target: u32,
    pub(super) height: AttackHeight,
    /// How good they are at it.
    pub(super) skill: u32,
    pub(super) is_missile: bool,
    pub(super) weapon: Damage,
    /// Whether that isn't bare hands.
    pub(super) is_armed: bool,
    pub(super) kind: DamageType,
    /// What the power bar does to the damage. Half of it changes nothing.
    pub(super) power: f32,
    /// What an attribute multiplies it by.
    pub(super) attribute: f32,
    /// What a critical hit adds: `Stack::blow`.
    pub(super) blow: f32,
    /// Where the attack came from.
    pub(super) from: Position,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Stage {
    /// The power bar fills until then.
    Waiting(f64),
    /// The player walks up to the target.
    Approaching(Charge),
    /// The hits land at these times, and then the swing ends. Those that landed are gone.
    Swinging([Option<f64>; 2], f64),
    /// An archer turns to the target until then. The rest is in `shots`, except that it
    /// ends as a swing does.
    Turning(f64),
    /// The arrow leaves the bow then.
    Aiming(f64),
    /// It should have left at this time, but isn't taken from the others yet.
    Releasing(f64),
}

impl Stage {
    /// Whether it's too late to call this one off.
    fn has_begun(self) -> bool {
        !matches!(self, Self::Waiting(_) | Self::Approaching(_))
    }
}

/// An attack, until the player stops or can't go on.
#[derive(Debug)]
pub(super) struct Attack {
    pub(super) order: Order,
    /// What to do after the next pause.
    pub(super) next: Option<Order>,
    pub(super) stage: Stage,
    /// The stance that the last swing began in. Whoever logs off meanwhile stands at peace.
    pub(super) stance: Stance,
    /// Whether the player already swung.
    pub(super) is_repeated: bool,
    /// Whether the player asked for this one, so it doesn't just go on by itself.
    is_asked: bool,
    pub(super) is_cancelled: bool,
}

pub(super) fn is_due(at: f64, now: f64) -> bool {
    at <= now || at > now + LONGEST
}

/// From when something counts that was due at `at`.
pub(super) fn since(at: f64, now: f64) -> f64 {
    let is_recent = (0.0..=CATCH_UP).contains(&(now - at));
    if is_recent { at } else { now }
}

/// A skill with the factor of a weapon and its spells. The precision and the rounding are those of
/// ACE's `GetEffectiveAttackSkill` and `GetTargetEffectiveDefenseSkill` (`Player_Combat.cs`).
pub(super) fn multiplied(skill: u32, factor: f32) -> u32 {
    (skill as f32 * factor).round_ties_even() as u32
}

impl Session {
    /// Something in a fight that the player's client has to know.
    ///
    /// Only the latest value of each vital waits, and of each spell on the character, so
    /// there's always room for it.
    pub(super) fn tell_own(&mut self, fight: Fight) {
        if let Fight::OwnVital(index, _) = fight {
            self.fights
                .retain(|it| !matches!(it, Fight::OwnVital(old, _) if *old == index));
        }
        if let Fight::Enchanted(new) = &fight {
            // Whatever its layer: a new cast replaces the old one. Those of worn items aren't here.
            self.fights
                .retain(|it| !matches!(it, Fight::Enchanted(old) if old.spell == new.spell));
        }
        self.fights.push(fight);
        self.tell_about_players();
    }

    pub(super) fn tell_own_vitals(&mut self) {
        for (index, vital) in self.details.traits.vitals.into_iter().enumerate() {
            self.tell_own(Fight::OwnVital(index, vital));
        }
    }

    /// How the character fights with what it holds. `Peace` if it can't.
    pub(super) fn stance_with_held(&self) -> Stance {
        let mut slots = self.held.iter().filter_map(Item::worn_in);
        let has_shield = slots.any(|slots| slots == EquipMask::SHIELD);
        let has_second = self.held.iter().any(Item::is_second_weapon);
        let has_caster = |item: &Item| item.stack.definition.kind == ItemType::CASTER.bits();
        if self.held.iter().any(has_caster) {
            return Stance::Magic;
        }
        if self.bow().is_some() {
            return match self.arrows().and_then(|_| self.launcher()) {
                Some(Launcher::Thrown) if has_shield => Stance::ThrownAndShield,
                Some(launcher) => Stance::Missiles(launcher),
                None => Stance::Peace,
            };
        }
        if has_second {
            // Also with nothing in the right hand: in the captures, that's the same stance.
            let mut weapons = self.held.iter().filter(|item| item.hand().is_some());
            let are_known = weapons.all(|item| item.stack.definition.weapon().is_some());
            return match are_known {
                true => Stance::TwoWeapons,
                false => Stance::Peace,
            };
        }
        let mut hands = self.held.iter().filter_map(Item::worn_in);
        let has_free_fist = hands.all(|slots| slots == EquipMask::SHIELD || hand(slots).is_none());
        match (self.weapon(Hand::Right), has_shield) {
            (Some(weapon), _) if weapon.skill == TWO_HANDED => Stance::TwoHanded,
            // Also with a shield, as in the captures.
            (Some(weapon), _) if weapon.attacks == PUNCHES => Stance::BareHands,
            (Some(_), false) => Stance::OneHanded,
            (Some(_), true) => Stance::OneHandedAndShield,
            // Also with only a shield: in the captures, that's the same stance.
            (None, _) if has_free_fist => Stance::BareHands,
            (None, _) => Stance::Peace,
        }
    }

    /// How the character stands in this mode. `Peace` if it can't fight like that.
    fn stance_for(&self, mode: CombatMode) -> Stance {
        let held = Some(self.stance_with_held());
        let held = held.filter(|stance| stance.mode() == mode);
        held.unwrap_or(Stance::Peace)
    }

    /// The weapon that the character holds in this hand, if it's one to fight with. One that
    /// takes both is in the right one.
    fn weapon(&self, hand: Hand) -> Option<Weapon> {
        self.weapon_with_id(hand).map(|(_, weapon)| weapon)
    }

    fn weapon_with_id(&self, hand: Hand) -> Option<(u32, Weapon)> {
        let held = self.held.iter();
        let mut held = held.filter(|item| item.is_second_weapon() == (hand == Hand::Left));
        held.find_map(|item| Some((item.id, item.stack.definition.weapon()?)))
    }

    fn has_two_weapons(&self) -> bool {
        self.body.state().motion.stance == Stance::TwoWeapons
    }

    /// The stance of the swing that the character makes now.
    fn swinging_stance(&self) -> Stance {
        let now = self.body.state().motion.stance;
        self.attack.as_ref().map_or(now, |attack| attack.stance)
    }

    /// The hand that the character swings with now.
    fn swinging_hand(&self) -> Hand {
        match self.swinging_stance() {
            Stance::TwoWeapons => self.hand,
            _ => Hand::Right,
        }
    }

    /// How many seconds this much of the power bar takes to fill.
    fn refill(&self, power: f32) -> f64 {
        let share = match self.has_two_weapons() {
            true => REFILL_WITH_TWO_WEAPONS,
            false => 1.0,
        };
        f64::from(power) * share
    }

    pub(super) fn is_exhausted(&self) -> bool {
        self.details.traits.vitals[STAMINA] == 0
    }

    /// How good the character is at hitting with this hand. What weapons add only counts in
    /// fights (ACE's `GetWeaponOffenseModifier` in `WorldObject_Weapon.cs`), and there are no
    /// swings without one.
    fn melee_attack(&self, hand: Hand) -> u32 {
        let traits = &self.details.traits;
        let skill_used = self.weapon(hand).map(|weapon| weapon.skill);
        let skill = match hand {
            Hand::Right => traits.melee_attack(skill_used),
            Hand::Left => traits.left_attack(skill_used),
        };
        let aura = traits.aura.attack;
        let factor = self.best_in_hands(|item| item.stack.attack() as f32 + aura);
        multiplied(skill, factor)
    }

    /// What a critical hit with the weapon in this hand adds. As in ACE, the left one goes by Dual
    /// Wield if that's the lower skill, as `melee_attack` does.
    fn blow(&self, hand: Hand) -> f32 {
        let weapons = self.held.iter().filter_map(|item| {
            let weapon = item.stack.definition.weapon()?;
            (item.is_second_weapon() == (hand == Hand::Left)).then_some((item, weapon.skill))
        });
        let Some((item, skill)) = weapons.into_iter().next() else {
            return USUAL_BLOW;
        };
        let traits = &self.details.traits;
        let is_worse = hand == Hand::Left && traits.dual_wield < traits.melee_attack(Some(skill));
        let skill = if is_worse { DUAL_WIELD } else { skill };
        item.stack.blow(&self.details.stats, skill)
    }

    /// How good the character is at evading melee attacks now. In the captures, those
    /// without stamina hardly ever did.
    pub(super) fn melee_defense(&self, now: f64) -> u32 {
        if self.is_exhausted() {
            return 0;
        }
        let skill = self.details.traits.melee_defense;
        multiplied(skill, self.weapon_defense(now))
    }

    /// What the weapon in the character's hand multiplies that by, which it only does in
    /// a fighting stance, as in ACE.
    fn weapon_defense(&self, now: f64) -> f32 {
        if !self.body.state().motion.stance.fights() {
            return 1.0;
        }
        let aura = self.details.traits.aura;
        self.best_in_hands(|item| {
            let aura = aura.and(&self.spells_on(now, item.id));
            item.stack.melee_defense() as f32 + aura.defense
        })
    }

    /// The highest factor of the weapons and the wand in the character's hands. 1 without any.
    /// Spells can make it less than 1.
    fn best_in_hands(&self, factor: impl Fn(&Item) -> f32) -> f32 {
        let is_weapon = |item: &&Item| {
            let place = item.hand().map(|(place, _)| place);
            place.is_some_and(|place| place != ParentLocation::Shield)
        };
        let held = self.held.iter().filter(is_weapon);
        held.map(factor).reduce(f32::max).unwrap_or(1.0)
    }

    /// The same for arrows, as in ACE.
    fn missile_defense(&self) -> u32 {
        let skill = self.details.traits.missile_defense;
        if self.is_exhausted() { 0 } else { skill }
    }

    /// What protects the character where a hit lands: the level of its armor there, and
    /// what its shield and its resistance leave of the damage. Its shield only counts against what's
    /// in front, and in a fighting stance (ACE's `GetShieldMod` in
    /// `Creature_Combat.cs`).
    pub(super) fn protection(
        &self,
        now: f64,
        location: &DamageLocation,
        kind: DamageType,
        from: &Position,
    ) -> [f32; 3] {
        let against = |(id, armor): (&u32, &Armor)| {
            let spells = self.spells_on(now, *id);
            armor.against(kind, &spells)
        };
        let armor = self.armor.iter().filter(|(_, it)| it.covers(location));
        let armor: f32 = armor.map(against).sum();
        let state = self.body.state();
        let [_, is_in_front] = self.body.position().side_of(from);
        let uses_shield = state.motion.stance.fights() && is_in_front;
        let shield = self.armor.iter();
        let shield = shield.filter(|(_, it)| it.is_shield && uses_shield);
        let shield: f32 = shield.map(against).sum();
        let shield = shield.min(self.details.traits.shield_limit);
        [
            armor + self.details.stats.enchantments.armor(),
            armor_factor(shield),
            self.resistance(kind),
        ]
    }

    /// What a hit there sounds like.
    pub(super) fn hit_sound(&self, location: &DamageLocation) -> Sound {
        hit_sound(self.armor.values(), location)
    }

    /// What's left of any damage of this kind. As in ACE, spells on attributes don't matter
    /// for this, and everyone takes half of any nether, whatever their attributes are:
    /// `GetNaturalResistance` in `Player_Combat.cs`, which quotes Turbine's announcement of Void
    /// Magic for that.
    pub(super) fn resistance(&self, kind: DamageType) -> f32 {
        let stats = &self.details.stats;
        let attributes = stats.base_attributes();
        let own = match kind {
            NETHER => 0.5,
            _ => natural_resistance(attributes[STRENGTH], attributes[ENDURANCE]),
        };
        stats.enchantments.resistance(kind, own)
    }

    /// How much stamina it costs to swing with this much of the power bar.
    ///
    /// A shot costs as much as a swing with the whole bar, whatever the archer uses of the
    /// accuracy bar: in the captures, about 1,600 shots with less mostly cost 2 too. In
    /// ACE, less is cheaper.
    pub(super) fn swing_cost(&self, power: f32) -> u32 {
        let held = self.held.iter();
        let held = held.filter(|item| item.worn_in().and_then(hand).is_some());
        let burden = held.map(|item| item.stack.burden());
        let burden = burden.fold(0, u32::saturating_add);
        stamina_cost(burden, power, self.base_endurance(), roll())
    }

    /// How much stamina it costs to be attacked, whether that hits or not, with the skill
    /// for evading that. Nothing at peace, as in ACE.
    fn defense_cost(&self, skill: u32) -> u32 {
        if !self.body.state().motion.stance.fights() {
            return 0;
        }
        let is_trained = self.details.stats.skills.get(skill).is_some();
        let is_free = is_trained && roll() < free_defense_chance(self.base_endurance());
        u32::from(!is_free)
    }

    fn base_endurance(&self) -> u32 {
        self.details.stats.attributes[ENDURANCE].base()
    }

    fn change_stance(&mut self, stance: Stance, is_forced: bool) {
        // Whoever just died doesn't get up for it.
        if self.is_falling() {
            return;
        }
        if self.body.state().motion.stance != stance {
            // The right one is next.
            self.hand = Hand::Left;
        }
        let state = self.body.fight(stance);
        self.tell_own(Fight::Stance { state, is_forced });
        self.left_magic |= stance != Stance::Magic;
        if stance.launcher().is_none() {
            self.put_arrow_away();
        }
    }

    /// Put the hands down for a while. The client stays in its mode.
    pub(super) fn rest(&mut self) {
        self.give_up();
        self.change_stance(Stance::Peace, false);
    }

    /// Get ready to fight again after a meal, if the player still wants that and can.
    /// Returns whether they are.
    pub(super) fn finish_meal(&mut self, now: f64) -> bool {
        let mode = self.mode_after_meal.take();
        let mode = mode.unwrap_or(CombatMode::NON_COMBAT);
        let stance = self.stance_for(mode);
        if mode != CombatMode::NON_COMBAT {
            self.change_stance(stance, stance.mode() != mode);
            self.raise_bow(now);
        }
        stance.fights()
    }

    /// Stop attacking at once. The next swing is no sooner than after the whole one.
    pub(super) fn give_up(&mut self) {
        self.end_attack(WeenieError::ActionCancelled);
    }

    /// The same for this reason.
    fn end_attack(&mut self, reason: WeenieError) {
        if let Some(attack) = self.attack.take() {
            if let Stage::Swinging(_, end) = attack.stage {
                self.swung_at = end;
            }
            self.tell_own(Fight::Done(Some(reason)));
        }
    }

    /// Stop running up to the target, which failed. This is how the captures have it.
    fn stop_short(&mut self, failure: Failure) {
        match failure {
            // In 3,351 captured ones, there was no other error. The motion came at the same time,
            // before or after.
            Failure::Stuck => {
                self.end_attack(WeenieError::CantGetThere);
                let state = self.body.halt();
                self.tell_own(Fight::Stance {
                    state,
                    is_forced: false,
                });
            }
            // The client was told how far to go, so it stops by itself: no motion came with any
            // of 376.
            Failure::TooFar => {
                self.tell_own(Fight::Error(WeenieError::YouChargedTooFar));
                self.end_attack(WeenieError::YouChargedTooFar);
                self.body.stop_short();
            }
        }
    }

    /// The target is gone, so go on with the next one, or give up. The pause counts from
    /// `at`. Returns whether there's a next one.
    pub(super) fn take_next(&mut self, at: f64) -> bool {
        let next = self.attack.as_mut().and_then(|attack| attack.next.take());
        let Some(next) = next else {
            self.give_up();
            return false;
        };
        let full = self.swung_at + self.refill(next.power);
        let Some(attack) = &mut self.attack else {
            return false;
        };
        let has_begun = attack.stage.has_begun();
        attack.stage = Stage::Waiting(at.max(full));
        attack.order = next;
        attack.is_asked = true;
        if has_begun {
            // The client hears that each one is over before the next one begins. In the
            // captures, it did 950,000 times, and 874 times it didn't, or that was lost.
            attack.is_repeated = true;
            self.tell_own(Fight::Done(None));
        }
        true
    }

    /// Stop attacking at once for something else. As in retail, the client is told that
    /// it's over even if there was no attack. Whoever calls this tells it how the
    /// character moves now.
    pub(super) fn drop_attack(&mut self) {
        if self.attack.is_some() {
            self.give_up();
        } else {
            self.tell_own(Fight::Done(Some(WeenieError::ActionCancelled)));
        }
        // Gestures don't end this, so archers would go on aiming.
        if matches!(self.body.state().motion.forward, Some(Forward::Aim(_))) {
            self.body.end_reload();
        }
    }

    /// Stop attacking. A swing that began goes on.
    pub(super) fn stop_attacking(&mut self) {
        match &mut self.attack {
            Some(attack) if attack.stage.has_begun() => {
                attack.is_cancelled = true;
                attack.next = None;
            }
            _ => self.give_up(),
        }
    }

    /// Stop attacking to log off. The client has to hear that an attack is over, or it
    /// doesn't let any of its characters use items until it's restarted
    /// (`HandleCommenceAttackEvent` and `HandleAttackDoneEvent` in CombatSystem.c of the
    /// client from September 2013, in Mag-nus/acclient-AI-RE at 6d74cf5).
    ///
    /// In 9 of 9 captures, a swing that had begun went on until its usual end, and the client
    /// heard then that it was over. In 3 of them, it hit after the player had asked to log
    /// off. In 8 of 8 between two swings, the client heard nothing. The captures have no
    /// shots like that, so an arrow that's still on the bow stays there.
    pub(super) fn leave_fight(&mut self) {
        match self.attack.as_ref().map(|attack| attack.stage) {
            Some(Stage::Swinging(..)) => self.stop_attacking(),
            Some(stage) if stage.has_begun() => self.give_up(),
            _ => self.attack = None,
        }
    }

    /// Whether the character walks up to what it attacks.
    pub(super) fn is_approaching(&self) -> bool {
        matches!(&self.attack, Some(it) if matches!(it.stage, Stage::Approaching(_)))
    }

    /// Someone who's ready to fight stays that way with what they hold now, if that's
    /// possible. In captures from four servers, clients were told the new stance and mode
    /// about 2,400 times after such a change.
    pub(super) fn fight_with_what_is_held(&mut self) {
        let (old, new) = (self.body.state().motion.stance, self.stance_with_held());
        if old.fights() && new != old && !self.threw_last() {
            self.change_stance(new, true);
        }
    }

    /// Stop if the character is ready to fight.
    pub(super) fn stop_fighting(&mut self) {
        if self.body.state().motion.stance.fights() {
            self.calm_down();
        }
    }

    /// The same, but the client is told in any case.
    pub(super) fn calm_down(&mut self) {
        self.give_up();
        self.change_stance(Stance::Peace, true);
    }

    /// The swing ends. Another one may follow, but not at the same target if that
    /// `is_over`.
    fn finish_swing(&mut self, at: f64, is_over: bool) {
        self.swung_at = at;
        let repeats = !self.attacks_once && !is_over;
        if let Some(mut attack) = self.attack.take() {
            let again = repeats.then(|| attack.order.clone());
            let target = attack.order.target;
            let stance = attack.stance;
            let next = attack.next.take();
            let next = next.filter(|next| !is_over || next.target != target);
            let is_asked = next.is_some();
            let next = next.or(again);
            self.attack = next.filter(|_| !attack.is_cancelled).map(|order| Attack {
                stage: Stage::Waiting(at + self.refill(order.power)),
                order,
                next: None,
                stance,
                is_repeated: true,
                is_asked,
                is_cancelled: false,
            });
        }
        self.tell_own(Fight::Done(None));
    }
}

impl State {
    /// Do what's due in all fights.
    pub(super) fn go_on_fighting(&mut self, now: f64) {
        let fighting = self.sessions.iter().filter(|(_, it)| it.attack.is_some());
        let mut fighting: Vec<u32> = fighting.map(|(id, _)| *id).collect();
        fighting.sort_unstable();
        for id in fighting {
            self.go_on(id, now);
        }
    }

    /// Whether `by` may attack `target` now, or why not. Every kind of attack asks this
    /// when it starts and again when it hits. It isn't about how far away the target is,
    /// or whether the attacker knows about it.
    ///
    /// Pets and monsters can attack each other, but no pet can attack a player or another pet, nor the
    /// other way around. That's as in ACE, and the maintainer decided it. In the captures, pets hit
    /// players now and then, and nobody knows why.
    pub(super) fn may_attack(&self, by: u32, target: u32) -> Result<(), Refusal> {
        let is_free = self.monsters.is_free(by) && self.monsters.is_free(target);
        let is_for_owner = self.monsters.is_pet(by) != self.monsters.is_pet(target);
        let attacker = self.sessions.get(&by);
        let player = self.sessions.get(&target);
        let is_ready = match attacker {
            Some(attacker) => !attacker.is_falling() && by != target,
            None => self.monsters.is_alive(by),
        };
        let is_there = match player {
            // Nobody can hurt someone whose client still loads.
            Some(player) => !player.body.state().hidden && !player.is_falling(),
            None => self.monsters.is_alive(target),
        };
        // Between two creatures, exactly one has to be a pet. Otherwise, neither can be.
        let is_between_creatures = attacker.is_none() && player.is_none();
        if !is_ready || !is_there || !is_free || is_for_owner != is_between_creatures {
            return Err(Refusal::Impossible);
        }
        match attacker.zip(player) {
            Some((attacker, player)) => {
                let status = attacker.avatar.killer_status;
                let allowed = status.may_attack(player.avatar.killer_status);
                allowed.map_err(Refusal::Mismatch)
            }
            None => Ok(()),
        }
    }

    /// Tell both players why an attack that would have hit did nothing. Retail did that
    /// at the end of the swing.
    pub(super) fn refuse_hit(&mut self, by: u32, target: u32, refusal: Refusal) {
        let Refusal::Mismatch(mismatch) = refusal else {
            return;
        };
        for (id, other, error) in [
            (by, target, mismatch.for_attacker()),
            (target, by, mismatch.for_target()),
        ] {
            let name = self.sessions.get(&other).map(|it| it.avatar.name.clone());
            if let Some(name) = name
                && let Some(session) = self.sessions.get_mut(&id)
                && session.fights.len() < MAX_WAITING
            {
                session.tell_own(Fight::Refused { error, name });
            }
        }
    }

    /// The damage rating of a player or a monster. Only players have more with something in
    /// their hands.
    pub(super) fn damage_rating(&self, now: f64, id: u32, is_armed: bool) -> i32 {
        if let Some(player) = self.sessions.get(&id) {
            let own = if is_armed { MASTERY } else { 0 };
            return own - player.details.stats.enchantments.weakness();
        }
        let living = self.monsters.get(id);
        living.map_or(0, |it| -it.affected_by(now).weakness())
    }

    /// Where a player or a living monster is.
    pub(super) fn place_of(&self, id: u32) -> Option<Position> {
        self.whereabouts(id).map(|it| it.position)
    }

    /// Someone as this kind of damage finds them. Their armor depends on where a hit lands, so
    /// it's only what spells add to a monster's here: see `Session::protection` and
    /// `Monster::armor`.
    pub(super) fn target(&self, now: f64, id: u32, kind: DamageType) -> Option<Target> {
        if let Some(player) = self.sessions.get(&id) {
            return Some(Target {
                name: player.avatar.name.clone(),
                place: *player.body.position(),
                height: HUMAN.height as f32,
                melee_defense: player.melee_defense(now),
                missile_defense: player.missile_defense(),
                magic_defense: player.details.traits.magic_defense,
                armor: 0.0,
                resistance: player.resistance(kind),
                max_health: player.health().1,
            });
        }
        let living = self.monsters.get(id).filter(|it| it.is_alive())?;
        let monster = &living.monster;
        let protection = monster.protection(kind);
        let spells = living.affected_by(now);
        Some(Target {
            name: monster.name.clone(),
            place: monster.position,
            height: monster.height * monster.scale,
            melee_defense: living.melee_defense(now),
            missile_defense: monster.missile_defense,
            magic_defense: spells.skill(MAGIC_DEFENSE, monster.magic_defense),
            armor: spells.armor(),
            resistance: spells.resistance(kind, 1.0) * protection.resistance,
            max_health: monster.max_health,
        })
    }

    /// The health of a monster or a player, and the most that they can have.
    pub(super) fn health_of(&self, id: u32) -> Option<(u32, u32)> {
        let player = self.sessions.get(&id).map(Session::health);
        player.or_else(|| self.monsters.health(id))
    }

    /// Tell players about what they selected, if its health changed.
    pub(super) fn tell_health(&mut self, now: f64) {
        let watching = self.sessions.iter().filter_map(|(id, session)| {
            let watched = session.watched.as_ref()?;
            watched.is_due(now).then_some((*id, watched.target))
        });
        let watching: Vec<(u32, u32)> = watching.collect();
        for (id, target) in watching {
            let health = self.health_of(target);
            let Some(session) = self.sessions.get_mut(&id) else {
                continue;
            };
            let Some(watched) = &mut session.watched else {
                continue;
            };
            watched.next_at = now + HEALTH_INTERVAL;
            if let Some((health, max)) = health.filter(|(health, _)| *health != watched.told) {
                watched.told = health;
                let share = share(health, max);
                session.tell_own(Fight::Health { target, share });
            }
        }
    }

    /// Do what's due in one player's fight.
    fn go_on(&mut self, id: u32, now: f64) {
        // Each step makes the next one due later, so this ends. A whole swing with
        // the pause before it has at most five.
        const MOST_STEPS: usize = 8;
        for _ in 0..MOST_STEPS {
            let Some(session) = self.sessions.get(&id) else {
                return;
            };
            let Some(stage) = session.attack.as_ref().map(|attack| attack.stage) else {
                return;
            };
            let is_archer = session.body.state().motion.stance.launcher().is_some();
            let goes_on = match stage {
                Stage::Waiting(at) if is_due(at, now) && is_archer => {
                    self.begin_shot(id, since(at, now), now)
                }
                Stage::Turning(at) if is_due(at, now) => {
                    self.take_aim(id, since(at, now), now);
                    false
                }
                Stage::Waiting(at) if is_due(at, now) => self.swing(id, since(at, now), now),
                Stage::Approaching(_) => self.swing(id, now, now),
                Stage::Swinging([Some(at), next], end) if is_due(at, now) => {
                    self.land(id, now);
                    let target = self.attack_of(id).map(|attack| attack.order.target);
                    let goes_on = target.is_some_and(|it| match self.may_attack(id, it) {
                        Ok(()) => true,
                        // Weapons that cleave still hit others then, as in the captures.
                        Err(Refusal::Impossible) => self.others_hit_by(id) > 0,
                        // A second strike would only say again why the first did nothing.
                        Err(Refusal::Mismatch(_)) => false,
                    });
                    if let Some(attack) = self.attack_of(id) {
                        attack.stage = Stage::Swinging([next.filter(|_| goes_on), None], end);
                    }
                    true
                }
                Stage::Swinging([None, _], at) if is_due(at, now) => {
                    let target = self.attack_of(id).map(|attack| attack.order.target);
                    let is_over = target.is_none_or(|it| self.may_attack(id, it).is_err());
                    if let Some(session) = self.sessions.get_mut(&id) {
                        session.finish_swing(since(at, now), is_over);
                    }
                    true
                }
                _ => false,
            };
            if !goes_on {
                return;
            }
        }
    }

    fn attack_of(&mut self, id: u32) -> Option<&mut Attack> {
        self.sessions.get_mut(&id)?.attack.as_mut()
    }

    /// Swing at the target, or walk up to it first. If it's gone, go on with the next
    /// one, or give up. The swing counts from `at`. Returns whether there can be more
    /// to do now.
    fn swing(&mut self, id: u32, at: f64, now: f64) -> bool {
        let Some(target) = self.attack_of(id).map(|attack| attack.order.target) else {
            return false;
        };
        let there = self.may_attack(id, target).ok();
        let there = there.and_then(|()| self.place_of(target));
        let Some(session) = self.sessions.get_mut(&id) else {
            return false;
        };
        let hand = match session.has_two_weapons() {
            true => session.hand.other(),
            false => Hand::Right,
        };
        let weapon = session.weapon(hand);
        // In the captures, both hands were as fast as the weapon in the right one: in 1,847 of
        // 1,850 pairs of swings. ACE takes the weapon that swings.
        let fast = session.weapon(Hand::Right);
        let weapon_time = fast.map_or(UNARMED_TIME, |weapon| weapon.time);
        // Also for bare hands, as in ACE (`GetWeaponSpeed` in `WorldObject_Weapon.cs`). They can't
        // get any faster.
        let weapon_time = session.details.traits.aura.time(weapon_time);
        let power = session.attack.as_ref().map(|attack| attack.order.power);
        let full = session.swung_at + session.refill(power.unwrap_or_default());
        let Some(attack) = &mut session.attack else {
            return false;
        };
        let state = session.body.state();
        let here = state.position;
        // Nobody swings in the air. They do when they land.
        if state.jump.is_some() {
            if let Stage::Waiting(due) = &mut attack.stage {
                *due = now;
            }
            return false;
        }
        let there = there.filter(|there| match attack.stage {
            // Those who go on by themselves don't go after everything. This limit only fits the
            // captures: of 133,294 such runs, 42 began further away, some perhaps just because
            // of old positions. When players asked for another target 15.5 to 60 m away in the
            // pause after a swing, retail had them run there, 168 times.
            Stage::Waiting(_) if !attack.is_asked => here.can_charge(there),
            _ => here.can_see(there, true),
        });
        let Some(there) = there else {
            return session.take_next(at);
        };
        let charges = session.charges;
        if !here.can_strike(&there) {
            if let Stage::Approaching(charge) = &mut attack.stage {
                if let Some(failure) = charge.go_on(now, here, &there) {
                    session.stop_short(failure);
                    self.announce(id, now);
                }
            } else {
                attack.stage = Stage::Approaching(Charge::new(now, here, &there, charges));
                let (own, others) = session.body.approach(now);
                let approach = |state| Fight::Approach {
                    by: id,
                    state,
                    target,
                    at: there,
                    manner: Manner::Attack { charges },
                };
                session.tell_own(approach(own));
                if let Some(others) = others {
                    self.show_fight(&here, Some(id), &approach(others));
                }
            }
            return false;
        }
        // They may have asked for more power on the way.
        if matches!(attack.stage, Stage::Approaching(_)) && full > now {
            attack.stage = Stage::Waiting(full);
            return false;
        }
        let swing = swing(
            state.motion.stance,
            hand,
            weapon.map(|weapon| weapon.attacks),
            &attack.order.height,
            attack.order.power,
        );
        let quickness = session.details.traits.attributes[QUICKNESS];
        let speed = swing_speed(quickness, weapon_time);
        let after = |seconds: f64| at + seconds / f64::from(speed);
        let power = attack.order.power;
        let hits = [Some(swing.lands), swing.lands_again].map(|it| it.map(after));
        attack.stage = Stage::Swinging(hits, after(swing.lasts));
        attack.stance = state.motion.stance;
        session.hand = hand;
        if attack.is_repeated {
            session.tell_own(Fight::Began);
        }
        session.give_up_protection();
        let [own, others] = session.body.strike();
        let strike = Strike {
            by: id,
            target,
            command: swing.command,
            speed,
            state: own,
            clings: true,
        };
        session.tell_own(Fight::Swing(strike.clone()));
        let strike = Strike {
            state: others,
            ..strike
        };
        self.show_fight(&here, Some(id), &Fight::Swing(strike));
        let cost = self.sessions.get(&id).map(|it| it.swing_cost(power));
        self.tire(now, id, cost.unwrap_or_default());
        true
    }

    /// Take stamina from a player who fights, as much as they have left.
    pub(super) fn tire(&mut self, now: f64, id: u32, cost: u32) {
        // What someone who logs off has is stored already.
        let can_tire = |it: &Session| it.leaves_at.is_none() && !it.is_exhausted();
        if !self.sessions.get(&id).is_some_and(can_tire) {
            return;
        }
        self.spend(now, id, STAMINA, cost);
        if let Some(session) = self.sessions.get_mut(&id)
            && session.is_exhausted()
            && !session.fights.contains(&Fight::Exhausted)
        {
            session.tell_own(Fight::Exhausted);
        }
    }

    /// Take the stamina that an attack costs the player who's attacked, with the skill for
    /// evading that.
    pub(super) fn tire_target(&mut self, now: f64, id: u32, skill: u32) {
        let cost = self.sessions.get(&id).map(|it| it.defense_cost(skill));
        self.tire(now, id, cost.unwrap_or_default());
    }

    /// See whether the player hits the target, and what that does to it.
    fn land(&mut self, id: u32, now: f64) {
        let Some(Order {
            target,
            height,
            power,
        }) = self.attack_of(id).map(|attack| attack.order.clone())
        else {
            return;
        };
        let more = self.others_hit_by(id);
        // The client turns to the target during a swing, but may not have said so yet. That
        // matters for whom else the weapon hits, also once the target is gone.
        if let Some(there) = self.place_of(target).filter(|_| more > 0)
            && let Some(session) = self.sessions.get_mut(&id)
        {
            session.body.face(&there);
        }
        let Some(session) = self.sessions.get(&id) else {
            return;
        };
        let here = *session.body.position();
        let stance = session.swinging_stance();
        let kind_of = |weapon: &Weapon| swing_damage(weapon.kind, weapon.attacks, stance, power);
        // In the captures, the exhausted hit as with an empty power bar.
        let hit_power = if session.is_exhausted() { 0.0 } else { power };
        let traits = &session.details.traits;
        let hand = session.swinging_hand();
        let (weapon_id, weapon) = session.weapon_with_id(hand).unzip();
        let skill_used = weapon.as_ref().map(|weapon| weapon.skill);
        let skill = session.melee_attack(hand);
        // As in ACE (`GetAttributeMod` in `Creature_Combat.cs`).
        let attribute = match skill_used {
            Some(FINESSE_WEAPONS) => COORDINATION,
            _ => STRENGTH,
        };
        let attribute = traits.attributes[attribute];
        // Spells add to weapons only, and before the variance (ACE's `BaseDamageMod.cs`).
        // TODO: Weapons that no spell can change (`ResistMagic`). There are none yet.
        let on_weapon = weapon_id.map(|id| session.spells_on(now, id));
        let bonus = traits.aura.and(&on_weapon.unwrap_or_default()).damage;
        let (whole, kind) = weapon.map_or((UNARMED, DamageType::BLUDGEONING), |weapon| {
            let most = (weapon.damage.most + bonus).max(0.0);
            (
                Damage {
                    most,
                    ..weapon.damage
                },
                kind_of(&weapon),
            )
        });
        let attempt = Attempt {
            by: id,
            target,
            height,
            skill,
            is_missile: false,
            weapon: whole,
            is_armed: weapon_id.is_some(),
            kind,
            power: hit_power,
            attribute: strength_factor(attribute),
            blow: session.blow(hand),
            from: here,
        };
        let others = self.others_in_front(id, target, more);
        self.try_to_hit(now, attempt.clone());
        for target in others {
            self.try_to_hit(
                now,
                Attempt {
                    target,
                    ..attempt.clone()
                },
            );
        }
    }

    /// How many others than the target each strike of a player can hit.
    fn others_hit_by(&self, id: u32) -> usize {
        let weapon = self
            .sessions
            .get(&id)
            .and_then(|it| it.weapon(it.swinging_hand()));
        weapon.map_or(0, |weapon| weapon.targets.saturating_sub(1) as usize)
    }

    /// Whom else a strike at `target` hits with a weapon that cleaves: the nearest ones in
    /// front of the attacker, up to `count` (ACE's `GetCleaveTarget` in
    /// `Creature_Melee.cs`).
    fn others_in_front(&self, by: u32, target: u32, count: usize) -> Vec<u32> {
        let Some(session) = self.sessions.get(&by).filter(|_| count > 0) else {
            return Vec::new();
        };
        let here = *session.body.position();
        let reach = CLEAVING_RANGE + session.avatar.appearance.width();
        let players = self.sessions.iter();
        let players = players.map(|(id, it)| (*id, it.avatar.appearance.width()));
        let everyone = players.chain(self.monsters.radii());
        let others = everyone.filter_map(|(id, radius)| {
            let there = self.place_of(id).filter(|_| id != target)?;
            let is_hit = here.is_within(reach + radius, &there)
                && here.side_of(&there)[1]
                && self.may_attack(by, id).is_ok();
            is_hit.then(|| (here.distance(&there), id))
        });
        let mut others: Vec<(f64, u32)> = others.collect();
        others.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        others.into_iter().take(count).map(|(_, id)| id).collect()
    }

    /// Whether a hit with a weapon or the body on a player or a monster is critical, whoever does
    /// it. Those on someone who logs off always are, as Turbine announced in August 2002, but not
    /// spells. In the captures, 231 of 236 were, from half a second after they asked for it, apart
    /// from 52 that an augmentation stopped, which doesn't exist here yet. Usually, it's 1 in 10.
    /// ACE does it at once, and already while they stand frozen (`DamageEvent.cs`).
    pub(super) fn is_critical(&self, target: u32) -> bool {
        let target = self.sessions.get(&target);
        target.is_some_and(|it| it.leaves_at.is_some()) || roll() < f64::from(CRITICAL_CHANCE)
    }

    /// See whether an attack hits, and what that does. Nothing, if the target or the
    /// attacker is dead or gone by now, or too far away.
    pub(super) fn try_to_hit(&mut self, now: f64, attempt: Attempt) {
        let Attempt {
            by: id,
            target,
            height,
            kind,
            from: here,
            ..
        } = attempt;
        if let Err(refusal) = self.may_attack(id, target) {
            self.refuse_hit(id, target, refusal);
            return;
        }
        let monster = || self.monsters.living(id).map(|it| it.name.clone());
        let attacker = self.sessions.get(&id).map(|it| it.avatar.name.clone());
        let attacker = attacker.or_else(monster);
        let Some((attacker, hit)) = attacker.zip(self.target(now, target, kind)) else {
            return;
        };
        let (is_near, defense, defense_skill) = if attempt.is_missile {
            let is_near = here.can_see(&hit.place, true);
            (is_near, hit.missile_defense, MISSILE_DEFENSE)
        } else {
            let is_near = here.can_charge(&hit.place);
            (is_near, hit.melee_defense, MELEE_DEFENSE)
        };
        if !is_near {
            return;
        }
        if self.is_shielded(target) {
            return;
        }
        self.provoke(target, id, now);
        self.tire_target(now, target, defense_skill);
        if let Some(living) = self.monsters.get_mut(target) {
            living.tire(1);
        }
        if roll() >= hit_chance(attempt.skill, defense) {
            if let Some(session) = self.sessions.get_mut(&id) {
                session.tell_own(Fight::Missed(hit.name));
            }
            self.tell_evaded(target, attacker);
            return;
        }
        let is_critical = self.is_critical(target);
        let spot = roll();
        let location = hit_location(&height, spot);
        let [_, is_in_front] = hit.place.side_of(&here);
        let body = self.monsters.living(target);
        let body = body.map_or(0.0, |it| it.armor(kind, &height, is_in_front, spot));
        let player = self.sessions.get(&target);
        let [armor, shield, resistance] = player
            .map_or([body + hit.armor, 1.0, hit.resistance], |player| {
                player.protection(now, &location, kind, &here)
            });
        let is_monsters = !self.sessions.contains_key(&id);
        let whole = whole_damage(
            attempt.weapon,
            roll() as f32,
            is_critical.then_some(attempt.blow),
            attempt.power,
            attempt.attribute,
            armor,
            shield,
        ) * rating_factor(self.damage_rating(now, id, attempt.is_armed));
        let round = if is_monsters {
            points
        } else {
            points_by_player
        };
        let (damage, unresisted) = (round(whole * resistance.max(0.0)), round(whole));
        let share = f64::from(damage) / f64::from(hit.max_health.max(1));
        if self.sessions.contains_key(&target) {
            let blow = Blow {
                by: id,
                name: &attacker,
                kind,
                is_critical,
            };
            let hit = Hit {
                damage,
                unresisted,
                height,
                location,
                from: here,
            };
            self.strike_player(now, target, &blow, hit);
            return;
        }
        let hurt = self.hurt_monster(now, id, target, damage);
        let left = self.monsters.health(target).map_or(0, |health| health.0);
        let struck = Fight::Struck {
            target,
            height,
            side: hit.place.side_of(&here),
            // TODO: a few monsters wore armor, and hits on them sounded like it.
            sound: Sound::HitFlesh1,
            blood: blood(damage, left, hit.max_health),
            wound: cry(unresisted, hit.max_health).map(|volume| (kind, volume)),
        };
        if let Some(session) = self.sessions.get_mut(&id) {
            session.tell_own(if hurt.is_fatal {
                Fight::Killed(describe_kill(&hit.name, kind, is_critical, roll()))
            } else {
                Fight::Hit {
                    name: hit.name,
                    kind,
                    damage,
                    share,
                    is_critical,
                }
            });
        }
        self.show_fight(&hit.place, None, &struck);
    }

    /// Tell everyone near `place` about something, except for one character. Someone
    /// with a lot of it waiting misses it.
    pub(super) fn show_fight(&mut self, place: &Position, except: Option<u32>, fight: &Fight) {
        for (id, session) in &mut self.sessions {
            let is_near = session.body.position().can_see(place, true);
            if Some(*id) != except && is_near && session.fights.len() < MAX_WAITING {
                session.tell_own(fight.clone());
            }
        }
    }
}

impl Presence {
    /// Do something in a fight, unless the player can't anymore.
    fn in_fight(&self, act: impl FnOnce(&mut Session)) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
            && session.leaves_at.is_none()
            && !session.is_falling()
        {
            act(session);
        }
    }

    /// Show an effect on the character to everyone else near. Its own client is told by
    /// its connection, in order with the rest.
    pub(crate) fn show_effect(&self, script: i32, speed: f32) {
        let Some(mut state) = self.world() else {
            return;
        };
        let Some(session) = state.sessions.get(&self.character) else {
            return;
        };
        let here = *session.body.position();
        let on = self.character;
        state.show_fight(&here, Some(on), &Fight::Effect { on, script, speed });
    }

    /// Get ready to fight with what the character holds, or stop that. If that isn't
    /// the `mode` that the client asked for, they stay at peace.
    pub(crate) fn change_stance(&self, now: f64, mode: CombatMode) {
        self.in_fight(|session| {
            if session.mode_after_meal.is_some() {
                session.mode_after_meal = Some(mode);
                return;
            }
            let stance = session.stance_for(mode);
            if !stance.fights() {
                session.give_up();
            }
            if mode == CombatMode::MISSLE && session.lacks_arrows() {
                session.tell_own(Fight::OutOfArrows);
            }
            session.change_stance(stance, stance.mode() != mode);
            session.raise_bow(now);
        });
        if let Some(mut state) = self.world() {
            state.announce(self.character, now);
        }
    }

    /// Whether the character is in a stance for fighting.
    pub(crate) fn is_ready_to_fight(&self) -> bool {
        let state = self.world();
        let session = state.as_ref().and_then(|s| s.sessions.get(&self.character));
        session.is_some_and(|session| session.body.state().motion.stance.fights())
    }

    /// Attack a monster or player that the client was told about, until the player stops.
    /// During an attack, this is what to do next. `mode` is the one that such an attack
    /// needs, and `power` how much of the power or accuracy bar it uses.
    pub(crate) fn attack(
        &self,
        now: f64,
        mode: CombatMode,
        target: u32,
        height: AttackHeight,
        power: f32,
    ) {
        let Some(mut state) = self.world() else {
            return;
        };
        let state = &mut *state;
        let Some(session) = state.sessions.get(&self.character) else {
            return;
        };
        let here = *session.body.position();
        let monster = state.monsters.in_sight(&here, &self.seen_monsters, target);
        let monster = monster.map(|(monster, _)| monster.position);
        let player = self.player_in_sight(state, &here, target);
        let there = monster.or_else(|| Some(*player?.body.position()));
        let is_archer = mode == CombatMode::MISSLE;
        let is_near = there.is_some_and(|there| {
            // `begin_shot` says so if it's too far.
            is_archer || here.can_see(&there, true)
        });
        let refusal = state.may_attack(self.character, target).err();
        // Clients can send any ID, so this says nothing about those out of sight.
        let mismatch = match refusal {
            Some(Refusal::Mismatch(mismatch)) => Some(mismatch).zip(player),
            _ => None,
        };
        let refused = mismatch.map(|(mismatch, player)| Fight::Refused {
            error: mismatch.for_attacker(),
            name: player.avatar.name.clone(),
        });
        let Some(session) = state.sessions.get_mut(&self.character) else {
            return;
        };
        let body = session.body.state();
        let can_fight =
            body.motion.stance.mode() == mode && !body.hidden && session.leaves_at.is_none();
        if refusal.is_some() || !is_near || !can_fight {
            if let Some(refused) = refused {
                session.tell_own(refused);
            }
            if session.attack.is_some() {
                session.stop_attacking();
            } else {
                session.tell_own(Fight::Done(Some(WeenieError::ActionCancelled)));
            }
            return;
        }
        let order = Order {
            target,
            height,
            // The client can send anything.
            power: if power.is_nan() {
                0.0
            } else {
                power.clamp(0.0, 1.0)
            },
        };
        // The client's power bar fills after each swing, so nobody has more power than this
        // sooner.
        let full = session.swung_at + session.refill(order.power);
        let changing = session.changing.as_ref();
        let holds_at = changing.map_or(now, |changing| changing.until);
        let walks_on = session.body.walks_on();
        match &mut session.attack {
            // Clients ask again and again on the way. In the captures, nobody was told to run
            // again for that, 6,961 of 6,972 times. This doesn't give them more time either.
            Some(attack)
                if walks_on
                    && matches!(attack.stage, Stage::Approaching(_))
                    && attack.order.target == target =>
            {
                attack.order = order;
                attack.is_asked = true;
                attack.next = None;
            }
            Some(attack)
                if attack.stage.has_begun()
                    || attack.is_repeated && matches!(attack.stage, Stage::Waiting(_)) =>
            {
                attack.next = Some(order);
                attack.is_cancelled = false;
            }
            // It didn't start yet, or the player is still on the way, so this one
            // replaces it.
            attack => {
                *attack = Some(Attack {
                    order,
                    next: None,
                    // Nor does a swing count from before they asked for it.
                    stage: Stage::Waiting(full.max(now).max(holds_at)),
                    stance: body.motion.stance,
                    is_repeated: false,
                    is_asked: true,
                    is_cancelled: false,
                });
            }
        }
        state.go_on(self.character, now);
    }

    pub(crate) fn stop_attacking(&self) {
        self.in_fight(Session::stop_attacking);
    }

    /// Set whether the player charges at what they attack. A run that began goes on as it is.
    pub(crate) fn charge(&self, on: bool) {
        if let Some(mut state) = self.world()
            && let Some(session) = state.sessions.get_mut(&self.character)
        {
            session.charges = on;
        }
    }

    /// Set whether the player only swings once per attack. Returns whether it's still
    /// theirs to set.
    pub(crate) fn attack_once(&self, once: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|s| s.sessions.get_mut(&self.character));
        session.map(|session| session.attacks_once = once).is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use super::*;
    use crate::appearance::CharacterSetup;
    use crate::combat::{SLASHES_AND_PIERCES, THRUSTS_AND_SLASHES};
    use crate::enchantments::{Enchantment, WeaponAura};
    use crate::experience::CharacterStats;
    use crate::fellowship::Fellow;
    use crate::items::enchanted::Enchanted;
    use crate::items::own::Values;
    use crate::items::starting::ROUND_SHIELD;
    use crate::items::{Definition, Own, Stack};
    use crate::monsters::{MonsterRecord, PartRecord, temporary};
    use crate::movement::Jump;
    use crate::spells::SpellRecord;
    use crate::store::MemoryStore;
    use crate::world::tests::{enchant as enchant_item, held_dagger};
    use crate::world::{Sighting, World};

    /// A world with this monster 1 m from a player who's ready to fight.
    async fn ready(change: impl Fn(&mut MonsterRecord)) -> (Arc<World>, Presence, u32) {
        let [mut monster, ..] = temporary();
        monster.idles.clear();
        monster.cell = Position::HOLTBURG.cell;
        monster.x = Position::HOLTBURG.origin[0] + 1.0;
        monster.y = Position::HOLTBURG.origin[1];
        monster.z = Position::HOLTBURG.origin[2];
        monster.melee_defense = 0;
        monster.attacks.clear();
        monster.health = 100_000; // It survives these tests.
        change(&mut monster);
        let id = monster.id;
        let store = MemoryStore::new().with_monsters(vec![monster]);
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut player = enter(&world, 1);
        player.look(0.0);
        player.change_stance(0.0, CombatMode::MELEE);
        player.look(0.0);
        (world, player, id)
    }

    fn enter(world: &Arc<World>, id: u32) -> Presence {
        let mut stats = CharacterStats::new();
        // So good that nobody evades it
        stats.attributes[0].innate = 1000;
        let fellow = Fellow::new(id, &format!("Player {id}"), &stats);
        let setup = CharacterSetup::default();
        let player = world.enter(
            0.0,
            fellow,
            setup,
            String::new(),
            stats,
            crate::store::Played::default(),
        );
        player.finish_loading(0.0);
        player
    }

    fn fights(player: &mut Presence, now: f64) -> Vec<Fight> {
        let sightings = player.look(now).into_iter();
        let fights = sightings.filter_map(|sighting| match sighting {
            Sighting::Fight(fight) => Some(fight),
            _ => None,
        });
        fights.collect()
    }

    fn count(fights: &[Fight], is: fn(&Fight) -> bool) -> usize {
        fights.iter().filter(|fight| is(fight)).count()
    }

    fn is_swing(fight: &Fight) -> bool {
        matches!(fight, Fight::Swing(_))
    }

    #[tokio::test]
    async fn cleaving_only_hits_whom_the_attacker_may_attack() {
        let (world, _player, monster) = ready(|_| {}).await;
        // At the same place as the player, which counts as in front
        let _others = [enter(&world, 2), enter(&world, 3)];
        let set = |id, status| set_status(&world, id, status);
        let hit = |target, count| world.lock().others_in_front(1, target, count);
        assert!(hit(monster, 5).is_empty(), "nobody is a killer");
        set(1, KillerStatus::Killer);
        set(3, KillerStatus::Killer);
        assert_eq!(hit(monster, 5), [3]);
        assert_eq!(
            hit(3, 5),
            [monster],
            "not the target again, nor the attacker"
        );
        set(2, KillerStatus::Killer);
        assert_eq!(hit(monster, 1), [2]);
        assert!(hit(monster, 0).is_empty(), "other weapons");
        world.lock().monsters.remove(monster);
        assert_eq!(hit(2, 5), [3]);
        assert_eq!(hit(monster, 5), [2, 3], "also if the target is gone");
    }

    #[tokio::test]
    async fn a_weapon_can_help_to_evade_melee_attacks_in_a_fight() {
        let (world, player, _) = ready(|_| {}).await;
        let change = |skill, stamina| {
            let mut state = world.lock();
            let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
            (traits.melee_defense, traits.missile_defense) = (skill, skill);
            traits.vitals[STAMINA] = stamina;
        };
        let defense = || {
            let session = &world.lock().sessions[&1];
            (session.melee_defense(0.0), session.missile_defense())
        };
        change(225, 10);
        player.hold(&[held_dagger()]);
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(defense(), (225, 225));

        let mut dagger = held_dagger();
        let values = Values {
            melee_defense: Some(2),
            ..Values::default()
        };
        dagger.stack.own = Own::new(values);
        player.hold(std::slice::from_ref(&dagger));
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(defense(), (230, 225), "229.5 is rounded");
        // Also one for casting spells, as in ACE.
        dagger.place = EquipMask::WAND.bits();
        Arc::make_mut(&mut dagger.stack.definition).kind = ItemType::CASTER.bits();
        player.hold(std::slice::from_ref(&dagger));
        player.change_stance(0.0, CombatMode::MAGIC);
        assert_eq!(defense(), (230, 225));
        change(225, 0);
        assert_eq!(defense(), (0, 0));
        change(u32::MAX, 10);
        assert_eq!(defense().0, u32::MAX);

        change(225, 10);
        player.change_stance(0.0, CombatMode::NON_COMBAT);
        assert_eq!(defense(), (225, 225), "at peace");
    }

    /// That it takes the better one of two weapons is from ACE.
    #[tokio::test]
    async fn a_weapon_that_lures_blades_makes_it_harder_to_evade_them() {
        const LURE_BLADE: u16 = 1606;
        let (world, player, _) = ready(|_| {}).await;
        player.set_age(0.0, 0);
        let change = |session: &mut Session| session.details.traits.melee_defense = 225;
        change(world.lock().sessions.get_mut(&1).unwrap());
        let defense = |held: &[Item], stance| {
            player.hold(held);
            player.change_stance(0.0, stance);
            world.lock().sessions[&1].melee_defense(0.0)
        };
        let mut dagger = held_dagger();
        enchant_item(&mut dagger, LURE_BLADE, -0.03);
        let one = std::slice::from_ref(&dagger);
        assert_eq!(defense(one, CombatMode::MELEE), 218, "218.25 is rounded");
        assert_eq!(defense(one, CombatMode::NON_COMBAT), 225, "at peace");

        let mut second = held_dagger();
        (second.id, second.place) = (second.id + 1, EquipMask::SHIELD.bits());
        let both = [dagger.clone(), second];
        assert_eq!(defense(&both, CombatMode::MELEE), 225);

        dagger.place = EquipMask::WAND.bits();
        Arc::make_mut(&mut dagger.stack.definition).kind = ItemType::CASTER.bits();
        assert_eq!(defense(&[dagger], CombatMode::MAGIC), 218);
    }

    #[tokio::test]
    async fn spells_on_a_weapon_change_its_damage() {
        const BLOOD_LOATHER: u16 = 36;
        let mut lost = Vec::new();
        for points in [-1000.0, 0.0, 1000.0] {
            let (world, mut player, id) = ready(|_| {}).await;
            player.set_age(0.0, 0);
            let mut dagger = held_dagger();
            enchant_item(&mut dagger, BLOOD_LOATHER, points);
            player.hold(&[dagger]);
            player.change_stance(0.0, CombatMode::MELEE);
            world.expire(3.0);
            player.attack(3.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            world.expire(4.5);
            let struck = |it: &Fight| matches!(it, Fight::Struck { .. });
            assert_eq!(count(&fights(&mut player, 4.5), struck), 1);
            lost.push(100_000 - world.lock().monsters.health(id).unwrap().0);
        }
        assert!(lost[0] <= 1, "{lost:?}");
        assert!(lost[1] > 1 && lost[2] > 10 * lost[1], "{lost:?}");
    }

    /// Weakening Curse I takes 1 point off the damage rating.
    #[tokio::test]
    async fn a_weakening_curse_makes_hits_of_players_weaker() {
        let mut lost = Vec::new();
        for points in [0.0, 1_000_000.0] {
            let (world, mut player, id) = ready(|_| {}).await;
            let mut spells = crate::spells::temporary().into_iter();
            let spell = spells.find(|it| it.id == 5379).unwrap();
            let spell = SpellRecord { points, ..spell };
            world.lock().change_stats(0.0, 1, |stats| {
                stats.enchantments.add(Enchantment::cast(&spell, 2, 0));
            });
            player.hold(&[held_dagger()]);
            player.change_stance(0.0, CombatMode::MELEE);
            world.expire(3.0);
            player.attack(3.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            world.expire(4.5);
            let struck = |it: &Fight| matches!(it, Fight::Struck { .. });
            assert_eq!(count(&fights(&mut player, 4.5), struck), 1);
            lost.push(100_000 - world.lock().monsters.health(id).unwrap().0);
        }
        assert!(lost[0] > 1 && lost[1] == 1, "{lost:?}");
    }

    #[tokio::test]
    async fn a_weakening_curse_comes_off_the_damage_rating_of_a_weapon() {
        let (world, _player, monster) = ready(|_| {}).await;
        let rating = |id, is_armed| world.lock().damage_rating(0.0, id, is_armed);
        assert_eq!([true, false].map(|it| rating(1, it)), [5, 0]);
        assert_eq!([true, false].map(|it| rating(monster, it)), [0, 0]);
        let spell = crate::spells::temporary();
        let spell = spell.into_iter().find(|it| it.id == 5379).unwrap();
        world.lock().change_stats(0.0, 1, |stats| {
            stats.enchantments.add(Enchantment::cast(&spell, 2, 0));
        });
        assert_eq!([true, false].map(|it| rating(1, it)), [4, -1]);
    }

    /// As in ACE, any weapon gives 5 points of damage rating, but bare hands don't.
    #[tokio::test]
    async fn only_players_with_a_weapon_have_a_damage_rating() {
        let mut dagger = held_dagger();
        let definition = Arc::make_mut(&mut dagger.stack.definition);
        (definition.damage, definition.damage_variance) = (Some(10), Some(0.0));
        // Critical hits always do the same: twice the most, which is 2.5 with bare hands.
        // Strength makes it 11.395 times as much, rounded up.
        for (held, expected) in [(None, 57), (Some(dagger), 240)] {
            let (world, mut player, id) = ready(|monster| {
                monster.health = 1_000_000;
                monster.parts.iter_mut().for_each(|part| part.armor = 0);
                (monster.slash_resistance, monster.pierce_resistance) = (1.0, 1.0);
                monster.bludgeon_resistance = 1.0;
            })
            .await;
            player.hold(held.as_slice());
            player.change_stance(0.0, CombatMode::MELEE);
            let mut critical = BTreeSet::new();
            for round in 0..200 {
                let now = 3.0 + 5.0 * f64::from(round);
                world.expire(now);
                player.attack(now, CombatMode::MELEE, id, AttackHeight::High, 0.5);
                world.expire(now + 2.0);
                world.expire(now + 4.0);
                critical.extend(
                    fights(&mut player, now + 4.0)
                        .iter()
                        .filter_map(|it| match it {
                            Fight::Hit {
                                damage,
                                is_critical: true,
                                ..
                            } => Some(*damage),
                            _ => None,
                        }),
                );
            }
            assert_eq!(Vec::from_iter(critical), [expected]);
        }
    }

    /// The same item with Crippling Blow
    fn imbued(mut item: Item) -> Item {
        let own = Own::parse(&"imbue=2".into());
        item.stack = Stack::with_own(&item.stack.definition, 1, None, own).unwrap();
        item
    }

    /// This dagger takes Light Weapons, which is a third of strength and coordination here. Each hand
    /// goes by its own weapon.
    #[tokio::test]
    async fn crippling_blow_makes_critical_hits_stronger() {
        let (world, player, _) = ready(|_| {}).await;
        world.lock().change_stats(0.0, 1, |stats| {
            stats.attributes[STRENGTH].innate = 330;
            stats.attributes[COORDINATION].innate = 330;
        });
        let in_left = |mut item: Item| {
            (item.id, item.place) = (item.id + 1, EquipMask::SHIELD.bits());
            item
        };
        let blows = |held: &[Item]| {
            player.hold(held);
            let state = world.lock();
            [Hand::Right, Hand::Left].map(|hand| state.sessions[&1].blow(hand))
        };
        let dagger = held_dagger;
        assert_eq!(blows(&[]), [1.0, 1.0]);
        assert_eq!(blows(&[dagger()]), [1.0, 1.0]);
        // (220 - 40) / 60
        assert_eq!(blows(&[imbued(dagger())]), [3.0, 1.0]);
        let left_only = [dagger(), in_left(imbued(dagger()))];
        assert_eq!(blows(&left_only), [1.0, 3.0]);
        // Dual Wield is two thirds of coordination, and the lower one counts: (160 - 40) / 60.
        world.lock().change_stats(0.0, 1, |stats| {
            stats.attributes[STRENGTH].innate = 420;
            stats.attributes[COORDINATION].innate = 240;
        });
        let both = [imbued(dagger()), in_left(imbued(dagger()))];
        assert_eq!(blows(&both), [3.0, 2.0]);
    }

    /// The most, and that times what the skill gives on top: 4 times as much here instead of
    /// twice.
    #[tokio::test]
    async fn only_critical_hits_do_more_with_crippling_blow() {
        let mut most = Vec::new();
        for is_imbued in [false, true] {
            let mut dagger = held_dagger();
            let definition = Arc::make_mut(&mut dagger.stack.definition);
            (definition.damage, definition.damage_variance) = (Some(100), Some(0.0));
            if is_imbued {
                dagger = imbued(dagger);
            }
            let (world, mut player, id) = ready(|monster| {
                monster.health = 1_000_000;
                monster.parts.iter_mut().for_each(|part| part.armor = 0);
                (monster.slash_resistance, monster.pierce_resistance) = (1.0, 1.0);
            })
            .await;
            world.lock().change_stats(0.0, 1, |stats| {
                stats.attributes[STRENGTH].innate = 330;
                stats.attributes[COORDINATION].innate = 330;
            });
            player.hold(&[dagger]);
            player.change_stance(0.0, CombatMode::MELEE);
            let mut hits = BTreeSet::new();
            for round in 0..200 {
                let now = 3.0 + 5.0 * f64::from(round);
                world.expire(now);
                player.attack(now, CombatMode::MELEE, id, AttackHeight::High, 0.5);
                world.expire(now + 2.0);
                world.expire(now + 4.0);
                for fight in fights(&mut player, now + 4.0) {
                    if let Fight::Hit {
                        damage,
                        is_critical,
                        ..
                    } = fight
                    {
                        hits.insert((is_critical, damage));
                    }
                }
            }
            most.push(Vec::from_iter(hits));
        }
        // 100 x 4.025 for strength x 1.05
        let normal = (false, 423);
        let expected = [vec![normal, (true, 846)], vec![normal, (true, 1691)]];
        assert_eq!(most, expected);
    }

    #[tokio::test]
    async fn a_weapons_own_numbers_auras_and_spells_on_it_count_together() {
        const LURE_BLADE: u16 = 1606;
        const BLOOD_LOATHER: u16 = 36;
        let (world, player, _) = ready(|_| {}).await;
        player.set_age(0.0, 0);
        let own = Own::new(Values {
            melee_defense: Some(2),
            ..Values::default()
        });
        let mut dagger = held_dagger();
        dagger.stack.own = own;
        enchant_item(&mut dagger, LURE_BLADE, -0.03);
        enchant(&world, |aura| aura.defense = 0.05);
        let change = |session: &mut Session| session.details.traits.melee_defense = 200;
        change(world.lock().sessions.get_mut(&1).unwrap());
        player.hold(&[dagger]);
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(world.lock().sessions[&1].melee_defense(0.0), 208);

        // The two spells only take all of the weapon's damage together.
        for (aura, on_weapon, hurts) in [
            (-1500.0, -1500.0, false),
            (-1500.0, 0.0, true),
            (0.0, -1500.0, true),
        ] {
            let (world, mut player, id) = ready(|_| {}).await;
            player.set_age(0.0, 0);
            enchant(&world, |it| it.damage = aura);
            let mut dagger = held_dagger();
            let own = Own::new(Values {
                damage: Some(3000),
                ..Values::default()
            });
            dagger.stack = Stack::with_own(&dagger.stack.definition, 1, None, own).unwrap();
            enchant_item(&mut dagger, BLOOD_LOATHER, on_weapon);
            player.hold(&[dagger]);
            player.change_stance(0.0, CombatMode::MELEE);
            world.expire(3.0);
            player.attack(3.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            world.expire(4.5);
            let struck = |it: &Fight| matches!(it, Fight::Struck { .. });
            assert_eq!(count(&fights(&mut player, 4.5), struck), 1);
            let lost = 100_000 - world.lock().monsters.health(id).unwrap().0;
            assert_eq!(lost > 100, hurts, "{aura} {on_weapon}: {lost}");
        }
    }

    /// That it multiplies the skill, that the better one of two weapons counts for both hands,
    /// and that it's rounded is from ACE.
    #[tokio::test]
    async fn a_weapon_can_help_to_hit() {
        let (world, player, _) = ready(|_| {}).await;
        let change = |one_handed, dual_wield| {
            let mut state = world.lock();
            let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
            (traits.one_handed, traits.dual_wield) = ([one_handed; 3], dual_wield);
        };
        let attack = |hand| world.lock().sessions[&1].melee_attack(hand);
        change(112, 100);
        player.hold(&[held_dagger()]);
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(attack(Hand::Right), 112);

        let mut dagger = held_dagger();
        let values = Values {
            attack: Some(4),
            ..Values::default()
        };
        dagger.stack.own = Own::new(values);
        player.hold(std::slice::from_ref(&dagger));
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(attack(Hand::Right), 116, "116.48 is rounded");

        let mut second = held_dagger();
        (second.id, second.place) = (second.id + 1, EquipMask::SHIELD.bits());
        player.hold(&[dagger, second]);
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(attack(Hand::Right), 116);
        assert_eq!(attack(Hand::Left), 104);
        change(u32::MAX, 10);
        assert_eq!(attack(Hand::Right), u32::MAX);
    }

    /// Change what spells do to the player's weapons.
    fn enchant(world: &World, change: impl FnOnce(&mut WeaponAura)) {
        let mut state = world.lock();
        change(&mut state.sessions.get_mut(&1).unwrap().details.traits.aura);
    }

    /// Defender also works on wands, as the client's text says. What's added to what is from the
    /// captures. That bare hands get nothing is from ACE.
    #[tokio::test]
    async fn auras_help_to_hit_and_to_evade_with_a_weapon() {
        let (world, player, _) = ready(|_| {}).await;
        let skills = |skill| {
            let mut state = world.lock();
            let traits = &mut state.sessions.get_mut(&1).unwrap().details.traits;
            (traits.one_handed, traits.melee_defense) = ([skill; 3], skill);
            traits.missile_defense = skill;
        };
        let current = || {
            let session = &world.lock().sessions[&1];
            let attack = session.melee_attack(Hand::Right);
            (
                attack,
                session.melee_defense(0.0),
                session.missile_defense(),
            )
        };
        skills(200);
        enchant(&world, |aura| (aura.attack, aura.defense) = (0.03, 0.05));
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(current(), (200, 200, 200), "bare hands");

        let mut dagger = held_dagger();
        let mut shield = dagger.clone();
        shield.place = EquipMask::SHIELD.bits();
        let round = crate::items::definitions::temporary();
        let round = round.into_iter().find(|it| it.class == ROUND_SHIELD);
        shield.stack = Stack::new(round.unwrap(), 1).unwrap();
        player.hold(&[shield]);
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(current(), (200, 200, 200), "only a shield");

        player.hold(std::slice::from_ref(&dagger));
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(current(), (206, 210, 200));
        // Halves go to the even number, as in ACE: 154.5 and 257.5.
        enchant(&world, |aura| aura.defense = 0.03);
        for (skill, better) in [(150, 154), (250, 258)] {
            skills(skill);
            assert_eq!(current(), (better, better, skill));
        }
        skills(200);
        // Nothing of ours does that yet.
        enchant(&world, |aura| (aura.attack, aura.defense) = (-0.03, -0.05));
        assert_eq!(current(), (194, 190, 200), "worse");
        enchant(&world, |aura| (aura.attack, aura.defense) = (0.03, 0.05));
        dagger.stack.own = Own::new(Values {
            attack: Some(4),
            melee_defense: Some(2),
            ..Values::default()
        });
        player.hold(std::slice::from_ref(&dagger));
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(current(), (214, 214, 200), "added to the weapon's own");
        let mut left = dagger.clone();
        left.place = EquipMask::SHIELD.bits(); // The slot for shields too
        player.hold(&[left]);
        player.change_stance(0.0, CombatMode::MELEE);
        assert_eq!(current(), (214, 214, 200), "only in the left hand");
        player.hold(std::slice::from_ref(&dagger));
        player.change_stance(0.0, CombatMode::MELEE);
        player.change_stance(0.0, CombatMode::NON_COMBAT);
        assert_eq!(current().1, 200, "at peace");

        let mut wand = held_dagger();
        wand.place = EquipMask::WAND.bits();
        Arc::make_mut(&mut wand.stack.definition).kind = ItemType::CASTER.bits();
        player.hold(&[wand]);
        player.change_stance(0.0, CombatMode::MAGIC);
        assert_eq!(current().1, 210);
    }

    #[tokio::test]
    async fn auras_make_swings_faster() {
        let speed = async |haste: f32, held: &[Item]| {
            let (world, mut player, id) = ready(|_| {}).await;
            enchant(&world, |aura| aura.haste = haste);
            player.hold(held);
            player.change_stance(0.0, CombatMode::MELEE);
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            let quickness = world.lock().sessions[&1].details.traits.attributes[QUICKNESS];
            let swings = fights(&mut player, 0.0);
            let speed = swings.iter().find_map(|it| match it {
                Fight::Swing(strike) => Some(strike.speed),
                _ => None,
            });
            (speed.unwrap(), quickness)
        };
        let mut dagger = held_dagger();
        Arc::make_mut(&mut dagger.stack.definition).weapon_time = Some(35);
        let dagger = std::slice::from_ref(&dagger);
        for (haste, time) in [(0.0, 35), (10.0, 25), (80.0, 0)] {
            let (speed, quickness) = speed(haste, dagger).await;
            assert_eq!(speed, swing_speed(quickness, time), "{haste}");
        }
        assert_eq!(speed(10.0, &[]).await, speed(0.0, &[]).await, "bare hands");
        let (slower, quickness) = speed(-10.0, &[]).await;
        assert_eq!(slower, swing_speed(quickness, 10), "bare hands");
    }

    #[tokio::test]
    async fn whoever_changes_what_they_hold_can_get_or_lose_other_items_meanwhile() {
        let stance = |world: &World| world.lock().sessions[&1].body.state().motion.stance;
        let dagger = held_dagger();
        let mut in_pack = dagger.clone();
        (in_pack.container, in_pack.place) = (0, 0);

        let (world, player, _) = ready(|_| {}).await;
        let seconds = player.change_hands(0.0, std::slice::from_ref(&dagger));
        assert!((seconds.unwrap() - 1.151).abs() < 1e-9);
        assert_eq!(stance(&world), Stance::OneHanded);
        assert!(!player.holds(dagger.id));
        // Spells only add to a weapon that's in the hand.
        world
            .lock()
            .sessions
            .get_mut(&1)
            .unwrap()
            .details
            .traits
            .aura
            .damage = 2.0;
        assert_eq!(player.weapon_aura(dagger.id).damage, 0.0);
        // Something else changed.
        player.let_go(std::slice::from_ref(&in_pack));
        player.hold(std::slice::from_ref(&in_pack));
        assert_eq!(stance(&world), Stance::OneHanded);
        assert!(!player.holds(dagger.id));
        player.hold(std::slice::from_ref(&dagger));
        player.keep_hands();
        assert_eq!(stance(&world), Stance::OneHanded);
        assert!(player.holds(dagger.id));

        // They put it away, but that doesn't work after all.
        assert!(player.change_hands(5.0, &[in_pack.clone()]).is_some());
        assert_eq!(stance(&world), Stance::BareHands);
        assert!(player.holds(dagger.id));
        assert_eq!(player.weapon_aura(dagger.id).damage, 2.0);
        player.keep_hands();
        assert_eq!(stance(&world), Stance::OneHanded);
        assert!(player.holds(dagger.id));

        // Somebody takes what they were about to hold.
        player.hold(&[]);
        assert!(player.change_hands(9.0, &[dagger]).is_some());
        player.hold(&[]);
        assert_eq!(stance(&world), Stance::BareHands);
        player.keep_hands();
        assert_eq!(stance(&world), Stance::BareHands);
        // The same stance takes no time.
        assert_eq!(player.change_hands(9.0, &[in_pack]), None);
    }

    /// How many swings there are in 101 seconds if the host looks this often.
    async fn swings_in_101_seconds(interval: f64) -> usize {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.5);
        let mut swings = 0;
        for step in 0..(101.0 / interval) as u32 {
            let now = f64::from(step) * interval;
            world.expire(now);
            swings += count(&fights(&mut player, now), is_swing);
        }
        swings
    }

    #[tokio::test]
    async fn monsters_heal_slowly() {
        let (world, _player, id) = ready(|_| {}).await;
        let health = || world.lock().monsters.health(id).unwrap().0;
        let max = health();
        world.expire(100.0);
        world.lock().hurt_monster(100.0, 1, id, 2);
        // It takes 15 times, and the first is 5 seconds after it was hurt.
        world.expire(100.0);
        world.expire(170.0);
        assert_eq!(health(), max - 2);
        world.expire(175.0);
        assert_eq!(health(), max - 1);
        world.expire(1000.0);
        assert_eq!(health(), max);
        // What it did before doesn't count.
        world.lock().hurt_monster(1000.0, 1, id, 1);
        world.expire(5000.0);
        world.expire(5070.0);
        assert_eq!(health(), max - 1);
    }

    #[tokio::test]
    async fn someone_who_did_not_look_is_told_the_latest_vitals_once() {
        let (world, mut player, _) = ready(|_| {}).await;
        world.expire(0.0);
        fights(&mut player, 0.0);
        let max = {
            let mut state = world.lock();
            let session = state.sessions.get_mut(&1).unwrap();
            let evaded = std::iter::repeat_n(Fight::Evaded(String::new()), MAX_WAITING);
            session.fights.extend(evaded);
            let traits = &mut session.details.traits;
            traits.vitals[1] = traits.max_vitals[1] - 10;
            traits.max_vitals[1]
        };
        for step in 1..=20 {
            world.expire(f64::from(step) * 5.0);
        }
        assert!(world.lock().sessions[&1].fights.len() <= MAX_WAITING + 3);
        let seen = fights(&mut player, 100.0);
        let told = seen
            .into_iter()
            .filter(|it| matches!(it, Fight::OwnVital(1, _)));
        assert_eq!(told.collect::<Vec<_>>(), [Fight::OwnVital(1, max)]);
    }

    #[tokio::test]
    async fn the_pace_does_not_depend_on_the_host() {
        // 1.15 s at speed 1.0345, and 0.5 s for the power
        let expected = (101.0_f64 / (1.15 * (1.0 - 10.0 / 300.0) + 0.5)).ceil() as usize;
        assert_eq!(swings_in_101_seconds(0.01).await, expected);
        assert_eq!(swings_in_101_seconds(0.2).await, expected);
    }

    #[tokio::test]
    async fn nobody_catches_up_on_swings_after_a_pause() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        fights(&mut player, 0.0);
        world.expire(1000.0);
        // Only the next one, as an empty power bar takes no time
        assert_eq!(count(&fights(&mut player, 1000.0), is_swing), 1);
        // The clock can also go back.
        for step in 0..20 {
            world.expire(f64::from(step) * 0.2);
        }
        let swings = count(&fights(&mut player, 4.0), is_swing);
        assert!((2..=5).contains(&swings), "{swings}");
    }

    #[tokio::test]
    async fn attacking_again_and_again_is_no_faster() {
        let (world, mut player, id) = ready(|_| {}).await;
        let mut swings = 0;
        for step in 0..100 {
            let now = f64::from(step) * 0.1;
            player.attack(now, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            if step % 2 == 0 {
                player.stop_attacking();
                player.attack(now, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            }
            world.expire(now);
            swings += count(&fights(&mut player, now), is_swing);
        }
        // Each takes 1.1 s, and then 1 s for the power.
        assert_eq!(swings, 5);
    }

    #[tokio::test]
    async fn nobody_attacks_a_dead_monster_that_they_asked_to_attack_again() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        player.attack(0.1, CombatMode::MELEE, id, AttackHeight::Low, 0.0);
        world.lock().hurt_monster(0.2, 2, id, u32::MAX);
        world.expire(1.4);
        let seen = fights(&mut player, 1.4).into_iter();
        let done = seen.filter(|it| matches!(it, Fight::Done(_)));
        assert_eq!(done.collect::<Vec<_>>(), [Fight::Done(None)]);
    }

    #[tokio::test]
    async fn changing_the_stance_in_a_swing_is_no_faster() {
        let (world, mut player, id) = ready(|_| {}).await;
        let mut swings = 0;
        for step in 0..100 {
            let now = f64::from(step) * 0.1;
            player.change_stance(now, CombatMode::NON_COMBAT);
            player.change_stance(now, CombatMode::MELEE);
            player.attack(now, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            world.expire(now);
            swings += count(&fights(&mut player, now), is_swing);
        }
        // Each takes 1.1 s, and then 1 s for the power.
        assert_eq!(swings, 5);
    }

    #[tokio::test]
    async fn the_exhausted_do_not_evade_players() {
        let (world, _player, _) = ready(|_| {}).await;
        let defense = |stamina| {
            let mut state = world.lock();
            let details = &mut state.sessions.get_mut(&1).unwrap().details;
            details.traits.vitals[STAMINA] = stamina;
            let target = state.target(0.0, 1, DamageType::BLUDGEONING);
            target.unwrap().melee_defense
        };
        assert!(defense(1) > 0);
        assert_eq!(defense(0), 0);
    }

    /// What a player's swings and hits with the whole power bar are like, while they always
    /// have this much stamina.
    async fn hits_with(held: &[Item], stamina: u32) -> (Vec<Command>, Vec<(DamageType, u32)>) {
        let (world, mut player, id) = ready(|_| {}).await;
        player.hold(held);
        player.change_stance(0.0, CombatMode::MELEE);
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        let (mut swings, mut hits) = (Vec::new(), Vec::new());
        for step in 0..500 {
            {
                let mut state = world.lock();
                let details = &mut state.sessions.get_mut(&1).unwrap().details;
                details.traits.vitals[STAMINA] = stamina;
            }
            let now = f64::from(step);
            world.expire(now);
            for fight in fights(&mut player, now) {
                match fight {
                    Fight::Swing(strike) => swings.push(strike.command),
                    Fight::Hit { kind, damage, .. } => hits.push((kind, damage)),
                    _ => {}
                }
            }
        }
        (swings, hits)
    }

    #[tokio::test]
    async fn the_exhausted_hit_as_with_an_empty_power_bar() {
        for (stamina, most) in [(0, 20), (60, 60)] {
            let (_, hits) = hits_with(&[], stamina).await;
            let top = hits.iter().map(|hit| hit.1).max().unwrap_or_default();
            assert!((most / 2..=most).contains(&top), "{top} with {stamina}");
        }
    }

    /// The kind of damage is that of the swing that everyone saw.
    #[tokio::test]
    async fn the_exhausted_still_slash() {
        let mut tops = Vec::new();
        for stamina in [0, 60] {
            let (swings, hits) = hits_with(&[held_dagger()], stamina).await;
            assert!(!swings.is_empty());
            assert!(swings.iter().all(|it| *it == Command::DoubleSlashHigh));
            assert!(hits.iter().all(|hit| hit.0 == DamageType::SLASHING));
            tops.push(hits.iter().map(|hit| hit.1).max().unwrap_or_default());
        }
        // The most is a critical hit, whose damage isn't left to chance. An empty power bar
        // leaves a third of what a full one does.
        assert!(
            tops[0] > 0 && tops[1].abs_diff(3 * tops[0]) <= 3,
            "{tops:?}"
        );
    }

    /// When a player who swings a dagger once hits, misses or kills a monster with this much
    /// health, and when they're done.
    async fn strikes_on(health: u32) -> (Vec<f64>, usize, Vec<f64>) {
        let (world, mut player, id) = ready(|it| it.health = health).await;
        player.hold(&[held_dagger()]);
        player.change_stance(0.0, CombatMode::MELEE);
        player.attack_once(true);
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        let (mut strikes, mut kills, mut done) = (Vec::new(), 0, Vec::new());
        for step in 0..500 {
            let now = f64::from(step) / 100.0;
            world.expire(now);
            for fight in fights(&mut player, now) {
                match fight {
                    Fight::Hit { .. } | Fight::Missed(_) => strikes.push(now),
                    Fight::Killed(_) => {
                        strikes.push(now);
                        kills += 1;
                    }
                    Fight::Done(_) => done.push(now),
                    _ => {}
                }
            }
        }
        (strikes, kills, done)
    }

    #[tokio::test]
    async fn a_dagger_strikes_twice() {
        // Quickness 10 and the dagger's 20 make it take 1.1 times as long as in the client's
        // files: 0.857, 1.667 and 2.619 s.
        let (strikes, kills, done) = strikes_on(100_000).await;
        assert_eq!((strikes, kills), (vec![0.95, 1.84], 0));
        assert_eq!(done, [2.89]);
    }

    #[tokio::test]
    async fn the_second_strike_does_nothing_to_the_dead() {
        let (strikes, kills, done) = strikes_on(1).await;
        assert_eq!(kills, 1);
        // The first one can miss, though hardly ever.
        assert!(strikes.len() == 1 || strikes == [0.95, 1.84]);
        assert_eq!(done.len(), 1);
    }

    /// Whether a swing began at `now`, and didn't hit or miss yet.
    fn only_begins(player: &mut Presence, now: f64) -> bool {
        let seen = fights(player, now);
        let lands = |fight: &Fight| matches!(fight, Fight::Hit { .. } | Fight::Missed(_));
        count(&seen, is_swing) == 1 && count(&seen, lands) == 0
    }

    #[tokio::test]
    async fn a_swing_does_not_count_from_before_the_player_asked() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack_once(true);
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        // It lasts 1.305 s.
        world.expire(1.4);
        fights(&mut player, 1.4);
        player.attack(2.2, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        assert!(only_begins(&mut player, 2.2));
        world.expire(3.4);
        let is_done = |fight: &Fight| matches!(fight, Fight::Done(_));
        assert_eq!(count(&fights(&mut player, 3.4), is_done), 0);
        world.expire(3.6);
        assert_eq!(count(&fights(&mut player, 3.6), is_done), 1);
    }

    #[tokio::test]
    async fn a_swing_after_a_jump_counts_from_the_landing() {
        let (world, mut player, id) = ready(|_| {}).await;
        let jump = |player: &Presence, jump: Option<Jump>| {
            let mut state = player.world().unwrap();
            state.sessions.get_mut(&1).unwrap().body.set_jump(jump);
        };
        let in_the_air = Jump {
            takeoff: Position::HOLTBURG,
            velocity: [0.0, 0.0, 5.0],
            movement_sequence: 0,
            gestures: 0,
            needs_position: 0,
        };
        jump(&player, Some(in_the_air));
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        for step in 0..5 {
            let now = f64::from(step) * 0.2;
            world.expire(now);
            assert_eq!(count(&fights(&mut player, now), is_swing), 0);
        }
        jump(&player, None);
        world.expire(0.9);
        assert!(only_begins(&mut player, 0.9));
    }

    fn swings_at(player: &mut Presence, now: f64) -> Vec<u32> {
        let seen = fights(player, now).into_iter();
        let targets = seen.filter_map(|fight| match fight {
            Fight::Swing(strike) => Some(strike.target),
            _ => None,
        });
        targets.collect()
    }

    /// A player who swung at the first of three monsters, and then was told to attack
    /// the second one, which is `away` meters away. The third is close too. Returns
    /// their IDs.
    async fn on_the_way(away: f32) -> (Arc<World>, Presence, [u32; 3]) {
        let monster = |id: u32, distance: f32| {
            let [mut monster, ..] = temporary();
            monster.idles.clear();
            MonsterRecord {
                id: monster.id + id,
                cell: Position::HOLTBURG.cell,
                x: Position::HOLTBURG.origin[0] + distance,
                y: Position::HOLTBURG.origin[1],
                z: Position::HOLTBURG.origin[2],
                attacks: Vec::new(),
                ..monster
            }
        };
        let monsters = [monster(0, 1.0), monster(1, away), monster(2, 2.0)];
        let ids = monsters.each_ref().map(|monster| monster.id);
        let store = MemoryStore::new().with_monsters(monsters.to_vec());
        let world = Arc::new(World::new());
        world.load_npcs(&store).await.unwrap();
        world.load_monsters(&store).await.unwrap();
        let mut player = enter(&world, 1);
        player.look(0.0);
        player.change_stance(0.0, CombatMode::MELEE);
        player.attack(0.0, CombatMode::MELEE, ids[0], AttackHeight::High, 0.0);
        player.attack(0.1, CombatMode::MELEE, ids[1], AttackHeight::High, 0.0);
        assert_eq!(swings_at(&mut player, 0.1), ids[..1]);
        (world, player, ids)
    }

    #[tokio::test]
    async fn someone_who_walks_up_to_a_monster_can_attack_another() {
        let (world, mut player, [_, _, near]) = on_the_way(10.0).await;
        world.expire(2.0);
        let approaches = |fight: &Fight| matches!(fight, Fight::Approach { .. });
        assert_eq!(count(&fights(&mut player, 2.0), approaches), 1);
        player.attack(2.1, CombatMode::MELEE, near, AttackHeight::High, 0.0);
        assert_eq!(swings_at(&mut player, 2.1), [near]);
    }

    #[tokio::test]
    async fn others_are_not_told_too_often_who_walks_up_to_a_monster() {
        let (world, mut player, id) = ready(|monster| monster.x += 8.0).await;
        let mut other = enter(&world, 2);
        other.look(0.0);
        let approaches = |fight: &Fight| matches!(fight, Fight::Approach { .. });
        let mut told = [0, 0];
        for _ in 0..1000 {
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            told[0] += count(&fights(&mut player, 0.0), approaches);
        }
        // If the player steers, the client cancels the attack (`TakeControlFromServer` in
        // ACCmdInterp.c of the client from September 2013, in Mag-nus/acclient-AI-RE at
        // 6d74cf5).
        assert_eq!(told[0], 1);
        for _ in 0..1000 {
            player.stop_attacking();
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            told[1] += count(&fights(&mut other, 0.0), approaches);
        }
        // The same limit as for all motions
        assert!((1..=30).contains(&told[1]), "{told:?}");
    }

    /// Put the player this far east of where players enter the world.
    fn step(player: &Presence, now: f64, x: f32) {
        let mut state = player.world().unwrap();
        let mut there = Position::HOLTBURG;
        there.origin[0] += x;
        let body = &mut state.sessions.get_mut(&1).unwrap().body;
        let walks_on = body.walks_on();
        body.teleport(now, there);
        body.finish_loading();
        if walks_on {
            body.approach(now);
        }
    }

    /// Clients do that, so an attack would never end otherwise.
    #[tokio::test]
    async fn asking_again_on_the_way_gives_no_more_time() {
        let (world, mut player, id) = ready(|monster| monster.x += 8.0).await;
        let mut seen = Vec::new();
        for tick in 0..12 {
            let now = f64::from(tick) * 0.2;
            world.expire(now);
            seen.extend(fights(&mut player, now));
            if seen.iter().any(|fight| matches!(fight, Fight::Done(_))) {
                break;
            }
            player.attack(now, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            seen.extend(fights(&mut player, now));
        }
        let stuck = Fight::Done(Some(WeenieError::CantGetThere));
        let [Fight::Approach { .. }, end, Fight::Stance { is_forced, .. }] = &seen[..] else {
            panic!("{seen:?}");
        };
        assert_eq!((end, is_forced), (&stuck, &false));
    }

    #[tokio::test]
    async fn whoever_gets_there_after_all_swings() {
        let (world, mut player, id) = ready(|monster| monster.x += 8.0).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        world.expire(1.8);
        step(&player, 1.8, 6.0);
        world.expire(2.0);
        assert_eq!(swings_at(&mut player, 2.0), [id]);
    }

    #[tokio::test]
    async fn repeated_attacks_also_end_if_the_target_cannot_be_reached() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        assert_eq!(swings_at(&mut player, 0.0), [id]);
        step(&player, 0.1, -8.0);
        let mut seen = Vec::new();
        for tick in 1..100 {
            let now = f64::from(tick) * 0.2;
            world.expire(now);
            seen.extend(fights(&mut player, now));
        }
        seen.retain(|fight| matches!(fight, Fight::Done(_) | Fight::Approach { .. }));
        let stuck = Fight::Done(Some(WeenieError::CantGetThere));
        let [first, Fight::Approach { .. }, end] = &seen[..] else {
            panic!("{seen:?}");
        };
        assert_eq!([first, end], [&Fight::Done(None), &stuck]);
    }

    /// The first approach or the first attack that ends for some reason, from then on.
    fn first_answer(world: &World, player: &mut Presence, from: f64) -> Option<Fight> {
        (0..20).find_map(|tick| {
            let now = from + f64::from(tick) * 0.2;
            world.expire(now);
            let mut seen = fights(player, now).into_iter();
            seen.find(|it| matches!(it, Fight::Approach { .. } | Fight::Done(Some(_))))
        })
    }

    #[tokio::test]
    async fn who_asks_for_something_far_away_during_a_fight_runs_there() {
        // During a swing at something else
        let (world, mut player, [_, far, _]) = on_the_way(20.0).await;
        let answer = first_answer(&world, &mut player, 0.2);
        let runs = matches!(answer, Some(Fight::Approach { target, .. }) if target == far);
        assert!(runs, "{answer:?}");

        // While the power bar fills, and the target is that far away by now
        for asks in [true, false] {
            let (world, mut player, id) = ready(|_| {}).await;
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            world.expire(1.4);
            fights(&mut player, 1.4);
            step(&player, 1.4, -20.0);
            if asks {
                player.attack(1.4, CombatMode::MELEE, id, AttackHeight::High, 0.0);
            }
            let answer = first_answer(&world, &mut player, 1.4);
            let runs = matches!(answer, Some(Fight::Approach { .. }));
            assert_eq!(runs, asks, "{answer:?}");
        }
    }

    #[tokio::test]
    async fn who_asks_again_on_the_way_also_runs_there_if_it_gets_far_away() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        step(&player, 0.1, -8.0);
        // The attack goes on by itself.
        world.expire(1.4);
        let approaches = |fight: &Fight| matches!(fight, Fight::Approach { .. });
        assert_eq!(count(&fights(&mut player, 1.4), approaches), 1);
        player.attack(1.4, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        // They get there while the power bar still fills, and then the target gets away.
        step(&player, 1.6, 0.0);
        world.expire(1.6);
        assert_eq!(fights(&mut player, 1.6), []);
        step(&player, 1.8, -20.0);
        let answer = first_answer(&world, &mut player, 1.8);
        assert!(matches!(answer, Some(Fight::Approach { .. })), "{answer:?}");
    }

    #[tokio::test]
    async fn asking_again_on_the_way_replaces_what_was_asked_before() {
        let (world, mut player, [first, _, near]) = on_the_way(10.0).await;
        player.attack(0.2, CombatMode::MELEE, first, AttackHeight::High, 1.0);
        world.expire(1.4);
        fights(&mut player, 1.4);
        player.attack(1.4, CombatMode::MELEE, near, AttackHeight::High, 0.0);
        step(&player, 1.4, -6.0);
        let answer = first_answer(&world, &mut player, 1.4);
        let runs = matches!(answer, Some(Fight::Approach { target, .. }) if target == first);
        assert!(runs, "{answer:?}");
        player.attack(2.6, CombatMode::MELEE, first, AttackHeight::High, 0.0);
        step(&player, 2.6, 0.0);
        let mut seen = Vec::new();
        for tick in 0..20 {
            let now = 2.6 + f64::from(tick) * 0.2;
            world.expire(now);
            seen.extend(swings_at(&mut player, now));
        }
        assert!(seen.len() > 1, "{seen:?}");
        assert!(seen.iter().all(|target| *target == first), "{seen:?}");
    }

    #[tokio::test]
    async fn more_power_on_the_way_takes_longer() {
        let (world, mut player, [_, far, _]) = on_the_way(10.0).await;
        // The first swing ends at 1.305 s.
        world.expire(1.4);
        player.attack(1.4, CombatMode::MELEE, far, AttackHeight::High, 1.0);
        fights(&mut player, 1.4);
        let step = |x: f32| {
            let mut state = player.world().unwrap();
            let mut there = Position::HOLTBURG;
            there.origin[0] += x;
            let body = &mut state.sessions.get_mut(&1).unwrap().body;
            body.teleport(1.4, there);
        };
        step(8.0);
        world.expire(2.2);
        assert!(swings_at(&mut player, 2.2).is_empty());
        world.expire(2.4);
        assert_eq!(swings_at(&mut player, 2.4), [far]);
    }

    #[tokio::test]
    async fn a_refused_attack_ends_the_one_before() {
        let cancelled = Fight::Done(Some(WeenieError::ActionCancelled));
        for (at, expected) in [
            (0.1, Fight::Done(None)), // In the swing, which goes on
            (1.4, cancelled),         // While the power bar fills
        ] {
            let (world, mut player, id) = ready(|_| {}).await;
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            world.expire(at);
            fights(&mut player, at);
            player.attack(at, CombatMode::MELEE, id + 5, AttackHeight::High, 1.0);
            let mut seen = Vec::new();
            for step in 0..50 {
                let now = at + f64::from(step) * 0.2;
                world.expire(now);
                seen.extend(fights(&mut player, now));
            }
            assert_eq!(count(&seen, is_swing), 0, "{at}");
            seen.retain(|fight| matches!(fight, Fight::Done(_)));
            assert_eq!(seen, [expected], "{at}");
        }
    }

    #[tokio::test]
    async fn if_a_target_is_gone_the_next_one_is_attacked() {
        let (world, mut player, [_, far, near]) = on_the_way(1.5).await;
        // The swing at the first one is over, and the power bar fills.
        player.attack(0.2, CombatMode::MELEE, far, AttackHeight::High, 1.0);
        world.expire(1.4);
        fights(&mut player, 1.4);
        player.attack(1.5, CombatMode::MELEE, near, AttackHeight::High, 1.0);
        world.lock().monsters.remove(far);
        let mut seen = Vec::new();
        for step in 0..10 {
            let now = 1.6 + f64::from(step) * 0.2;
            world.expire(now);
            seen.extend(swings_at(&mut player, now));
        }
        assert_eq!(seen, [near]);
    }

    /// Only the head has any armor here, and nobody hits it from behind.
    #[tokio::test]
    async fn it_matters_which_part_of_a_monster_is_hit() {
        for (height, north, is_armed, expected) in [
            (AttackHeight::High, 1.0, false, 501),
            (AttackHeight::High, -1.0, false, 1000),
            (AttackHeight::Low, 1.0, false, 1000),
            // 5% more
            (AttackHeight::High, 1.0, true, 526),
            (AttackHeight::Low, 1.0, true, 1050),
        ] {
            let changed = ready(|monster| {
                monster.health = 1_000_000;
                (monster.slash_armor, monster.slash_resistance) = (0.5, 1.0);
                let head = PartRecord {
                    part: 0,
                    armor: 133,
                    high: 1.0,
                    medium: 0.0,
                    low: 0.0,
                    high_behind: 0.0,
                    medium_behind: 0.0,
                    low_behind: 0.0,
                };
                let rest = PartRecord {
                    part: 1,
                    armor: 0,
                    high: 0.0,
                    low: 1.0,
                    high_behind: 1.0,
                    ..head
                };
                monster.parts = vec![head, rest];
            });
            let (world, mut player, id) = changed.await;
            let mut state = world.lock();
            let monster = state.monsters.living(id).unwrap().position;
            let from = monster.ahead(north, 0.0);
            for _ in 0..50 {
                let attempt = Attempt {
                    by: 1,
                    target: id,
                    height: height.clone(),
                    skill: 1_000_000,
                    is_missile: false,
                    weapon: Damage {
                        most: 1000.0,
                        variance: 0.0,
                    },
                    is_armed,
                    kind: DamageType::SLASHING,
                    power: 0.5,
                    attribute: 1.0,
                    blow: USUAL_BLOW,
                    from,
                };
                state.try_to_hit(0.0, attempt);
            }
            drop(state);
            let mut damage = BTreeSet::new();
            for fight in fights(&mut player, 0.0) {
                if let Fight::Hit {
                    damage: points,
                    is_critical: false,
                    ..
                } = fight
                {
                    damage.insert(points);
                }
            }
            // 66.5 leaves a bit more than half, and hits round up.
            assert_eq!(Vec::from_iter(damage), [expected], "{height:?} {north}");
        }
    }

    #[tokio::test]
    async fn a_heavy_hit_makes_a_wound() {
        // Whether the monster resists the hit doesn't matter.
        for (health, resistance, expected) in [(5, 1.0, true), (1000, 1.0, false), (5, 0.0, true)] {
            let changed = ready(|monster| {
                monster.health = health;
                monster.bludgeon_resistance = resistance;
            });
            let (world, mut player, id) = changed.await;
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            world.expire(0.5);
            let seen = fights(&mut player, 0.5);
            let wound = seen.iter().find_map(|fight| match fight {
                Fight::Struck { wound, .. } => Some(wound.is_some()),
                _ => None,
            });
            assert_eq!(wound, Some(expected), "{seen:?}");
        }
    }

    #[tokio::test]
    async fn leaving_or_recalling_ends_the_fight() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        fights(&mut player, 0.0);
        player.recall(0.1);
        let cancelled = [Fight::Done(Some(WeenieError::ActionCancelled))];
        assert_eq!(fights(&mut player, 0.1), cancelled);
        world.expire(2.0);
        assert_eq!(fights(&mut player, 2.0), []);

        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        fights(&mut player, 0.0);
        let state = player.log_off(0.1).unwrap().state;
        assert!(!state.motion.stance.fights());
        player.attack(0.2, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        player.change_stance(0.2, CombatMode::MELEE);
        world.expire(2.0);
        world.expire(4.9);
        let seen = fights(&mut player, 4.9);
        assert_eq!(count(&seen, is_swing), 0, "{seen:?}");
        let is_done = |it: &Fight| matches!(it, Fight::Done(_));
        assert_eq!(count(&seen, is_done), 1, "{seen:?}");
    }

    /// As in all 9 captures of someone who logged off during a swing. In 3 of them, the hit
    /// landed after that.
    #[tokio::test]
    async fn a_swing_goes_on_while_logging_off() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        fights(&mut player, 0.0);
        player.log_off(0.1).unwrap();
        assert_eq!(fights(&mut player, 0.1), []);
        let steps = (2..49).map(|step| f64::from(step) / 10.0);
        let seen = steps.flat_map(|now| {
            world.expire(now);
            fights(&mut player, now)
        });
        let seen: Vec<_> = seen
            .filter(|it| matches!(it, Fight::Hit { .. } | Fight::Done(_)))
            .collect();
        assert!(
            matches!(seen[..], [Fight::Hit { .. }, Fight::Done(None)]),
            "{seen:?}"
        );
    }

    /// Whoever logs off stands at peace at once, but their swing began before.
    #[tokio::test]
    async fn logging_off_does_not_change_a_swing_that_began() {
        let mut dagger = held_dagger();
        let weapon = Arc::make_mut(&mut dagger.stack.definition);
        weapon.attack_type = Some(THRUSTS_AND_SLASHES);
        weapon.damage_type = Some(SLASHES_AND_PIERCES.bits());
        for leaves in [false, true] {
            let (world, mut player, id) = ready(|_| {}).await;
            player.hold(std::slice::from_ref(&dagger));
            player.change_stance(0.0, CombatMode::MELEE);
            player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.1);
            if leaves {
                player.log_off(0.1).unwrap();
            }
            world.expire(1.5);
            let seen = fights(&mut player, 1.5);
            let kind = seen.iter().find_map(|it| match it {
                Fight::Hit { kind, .. } => Some(*kind),
                _ => None,
            });
            assert_eq!(kind, Some(DamageType::PIERCING), "{leaves} {seen:?}");
        }
    }

    /// Retail's clients heard nothing more then, in 8 of 8 captures.
    #[tokio::test]
    async fn logging_off_between_swings_ends_the_fight_silently() {
        let (world, mut player, id) = ready(|_| {}).await;
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 1.0);
        let mut steps = (1..40).map(|step| f64::from(step) / 10.0);
        let pause = steps.find(|now| {
            world.expire(*now);
            fights(&mut player, *now).contains(&Fight::Done(None))
        });
        player.log_off(pause.unwrap()).unwrap();
        world.expire(4.9);
        assert_eq!(fights(&mut player, 4.9), []);
    }

    #[tokio::test]
    async fn someone_who_does_not_look_misses_fights_but_no_more() {
        let (world, mut player, id) = ready(|_| {}).await;
        let mut other = enter(&world, 2);
        other.look(0.0);
        player.attack(0.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        for step in 0..1000 {
            let now = f64::from(step) * 0.2;
            world.expire(now);
            fights(&mut player, now);
        }
        assert_eq!(world.lock().sessions[&2].fights.len(), MAX_WAITING);
        assert!(count(&fights(&mut other, 200.0), is_swing) > 1);
        player.stop_attacking();
        world.expire(202.0);
        player.attack(204.0, CombatMode::MELEE, id, AttackHeight::High, 0.0);
        assert_eq!(count(&fights(&mut other, 204.0), is_swing), 1);
    }

    #[tokio::test]
    async fn imperiled_monsters_lose_more_health() {
        let (world, mut player, id) = ready(|_| {}).await;
        let spells = crate::spells::temporary();
        let mut spell = spells.into_iter().find(|it| it.id == 25).unwrap();
        // So much that it doesn't depend on luck
        spell.points = -10_000.0;
        let mut hits = Vec::new();
        for start in [0.0, 20.0] {
            player.attack(start, CombatMode::MELEE, id, AttackHeight::High, 1.0);
            for step in 0..50 {
                let now = start + f64::from(step) * 0.2;
                world.expire(now);
                for fight in fights(&mut player, now) {
                    if let Fight::Hit { damage, .. } = fight {
                        hits.push((start, damage));
                    }
                }
            }
            player.stop_attacking();
            let mut state = world.lock();
            state
                .monsters
                .get_mut(id)
                .unwrap()
                .enchant(start + 19.0, &spell, 1);
        }
        let of = |start: f64| hits.iter().filter(move |it| it.0 == start).map(|it| it.1);
        let (most, least) = (of(0.0).max().unwrap(), of(20.0).min().unwrap());
        assert!(least > 10 * most, "{hits:?}");
    }

    #[tokio::test]
    async fn spells_change_armor_and_resistances() {
        let (world, _player, id) = ready(|_| {}).await;
        let spell = |id| {
            let mut spells = crate::spells::temporary().into_iter();
            spells.find(|it| it.id == id).unwrap()
        };
        let mut state = world.lock();
        let fire = DamageType::FIRE;
        let before = state.target(0.0, id, fire).unwrap();
        let monster = state.monsters.get_mut(id).unwrap();
        monster.enchant(0.0, &spell(21), 1);
        monster.enchant(0.0, &spell(25), 1);
        let after = state.target(0.0, id, fire).unwrap();
        assert_eq!(after.armor, before.armor - 20.0);
        assert_eq!(after.resistance, before.resistance * 1.1);
        let cold = state.target(0.0, id, DamageType::COLD).unwrap();
        assert_eq!(cold.resistance, before.resistance, "both are 1.42");

        let head = hit_location(&AttackHeight::High, 0.0);
        let protection = |state: &State, kind| {
            let session = &state.sessions[&1];
            session.protection(0.0, &head, kind, session.body.position())
        };
        state.change_stats(0.0, 1, |stats| stats.attributes[STRENGTH].innate = 10);
        assert_eq!(protection(&state, fire), [0.0, 1.0, 1.0]);
        state.change_stats(0.0, 1, |stats| {
            for id in [24, 20] {
                let new = Enchantment::cast(&spell(id), 1, 0);
                stats.enchantments.add(new);
            }
        });
        assert_eq!(protection(&state, fire), [20.0, 1.0, 0.91]);
        assert_eq!(protection(&state, DamageType::COLD), [20.0, 1.0, 1.0]);
        // Bolts ask for this.
        assert_eq!(state.target(0.0, 1, fire).unwrap().resistance, 0.91);
    }

    /// Both numbers of the armor get better, and the second counts up to 2: that's ACE's.
    #[tokio::test]
    async fn spells_on_armor_protect_whoever_wears_it() {
        let (world, player, _) = ready(|_| {}).await;
        player.set_age(0.0, 100);
        let slashing = DamageType::SLASHING;
        let head = hit_location(&AttackHeight::High, 0.0);
        let protection = |now: f64, kind| {
            let state = world.lock();
            let session = &state.sessions[&1];
            session.protection(now, &head, kind, session.body.position())[0]
        };
        let near = |one: f32, other: f32| (one - other).abs() < 0.001;
        for (factor, better) in [(1.2_f32, 1.311), (1.95, 2.0), (3.0, 2.0)] {
            let mut definitions = crate::items::definitions::temporary().into_iter();
            let cap = definitions.find(|it| it.class == 118).unwrap();
            let cap = Definition {
                armor_slashing: Some(factor),
                ..cap
            };
            let mut spells = None;
            for id in [51, 37] {
                let mut known = crate::spells::temporary().into_iter();
                let spell = known.find(|it| it.id == id).unwrap();
                let new = Enchantment::cast(&spell, 1, 100);
                spells = Some(Enchanted::add(spells.as_ref(), new, Vec::new(), 100, true).0);
            }
            let mut cap = Item {
                id: 0x8000_0001,
                stack: Stack::new(cap, 1).unwrap(),
                container: crate::items::WORN,
                place: EquipMask::HEAD.bits(),
            };
            player.hold(std::slice::from_ref(&cap));
            assert!(near(protection(0.0, slashing), 20.0 * factor.min(2.0)));
            let acid = protection(0.0, DamageType::ACID);
            cap.stack = cap.stack.with_enchanted(spells).unwrap();
            player.hold(std::slice::from_ref(&cap));
            assert!(near(protection(0.0, slashing), 40.0 * better));
            assert!(near(protection(0.0, DamageType::ACID), 2.0 * acid));
        }
        // They run out by themselves.
        player.set_age(0.0, 1900);
        assert!(near(protection(0.0, slashing), 40.0));
    }

    /// Two Player Killers Lite next to each other. The first is ready to fight.
    fn rivals() -> (Arc<World>, Presence, Presence) {
        let world = Arc::new(World::new());
        let mut players = [enter(&world, 1), enter(&world, 2)];
        for (id, player) in (1..).zip(&mut players) {
            player.look(0.0);
            set_status(&world, id, KillerStatus::Lite);
        }
        let [mut player, mut other] = players;
        player.change_stance(0.0, CombatMode::MELEE);
        player.look(0.0);
        other.look(0.0);
        (world, player, other)
    }

    fn set_status(world: &World, id: u32, status: KillerStatus) {
        let mut state = world.lock();
        state.sessions.get_mut(&id).unwrap().avatar.killer_status = status;
    }

    #[tokio::test]
    async fn both_hear_why_a_hit_on_a_player_did_nothing() {
        let (world, mut player, mut other) = rivals();
        player.attack(0.0, CombatMode::MELEE, 2, AttackHeight::High, 0.0);
        assert!(only_begins(&mut player, 0.0));
        other.look(0.0);
        set_status(&world, 2, KillerStatus::Harmless);
        world.expire(1.0);
        let refused = |error, name: &str| {
            let name = name.into();
            [Fight::Refused { error, name }]
        };
        let error = WeenieErrorWithString::YouFailToAffectTheyAreNotPK;
        assert_eq!(fights(&mut player, 1.0), refused(error, "Player 2"));
        let error = WeenieErrorWithString::FailsToAffectYouYouAreNotPK;
        assert_eq!(fights(&mut other, 1.0), refused(error, "Player 1"));
        // And there's no other swing.
        world.expire(1.4);
        assert_eq!(fights(&mut player, 1.4), [Fight::Done(None)]);
        world.expire(5.0);
        assert_eq!(count(&fights(&mut player, 5.0), is_swing), 0);
    }

    #[tokio::test]
    async fn both_hear_only_once_why_two_strikes_did_nothing() {
        let (world, mut player, mut other) = rivals();
        player.hold(&[held_dagger()]);
        player.change_stance(0.0, CombatMode::MELEE);
        player.attack(0.0, CombatMode::MELEE, 2, AttackHeight::High, 0.0);
        set_status(&world, 2, KillerStatus::Harmless);
        world.expire(1.0);
        world.expire(2.0);
        let is_refused = |fight: &Fight| matches!(fight, Fight::Refused { .. });
        let seen = fights(&mut player, 2.0);
        assert_eq!(count(&seen, is_swing), 1);
        assert_eq!(count(&seen, is_refused), 1);
        assert_eq!(count(&fights(&mut other, 2.0), is_refused), 1);
        world.expire(2.9);
        assert_eq!(fights(&mut player, 2.9), [Fight::Done(None)]);
    }

    #[tokio::test]
    async fn an_attack_ends_when_the_other_player_leaves() {
        let (world, mut player, other) = rivals();
        player.attack(0.0, CombatMode::MELEE, 2, AttackHeight::High, 0.0);
        drop(other);
        assert!(!world.has(2));
        world.expire(1.0);
        world.expire(1.4);
        world.expire(5.0);
        let seen = fights(&mut player, 5.0);
        assert_eq!(count(&seen, is_swing), 1);
        assert_eq!(count(&seen, |it| matches!(it, Fight::Done(None))), 1);
    }
}
