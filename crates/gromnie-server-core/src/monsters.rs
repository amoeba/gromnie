//! Monsters: what they're like, and where they stand.
//!
//! They're in the world database, as two tables like those of NPCs: `monster_definitions` and
//! `monster_placements`. How they attack is in a third one, `monster_attacks`, what protects
//! each part of their bodies in `monster_parts`, which spells they cast in `monster_spells`,
//! the trophies and other fixed items in their corpses in `monster_drops`, and the random
//! treasure there in `treasure_types`, `treasure_chances` and `treasure_items` (see
//! `treasure`), what they hold in `monster_holds`, which textures and body parts they have
//! instead of their setup's in `monster_textures` and `monster_models`, what they do while
//! they're calm in `monster_idles`, and which quests count how many of them someone killed in
//! `monster_quests`. Where those in dungeons can go is in `monster_floors`. The server reads
//! them once, so changes need a restart. What happens to a monster is only in memory: see
//! `world::monsters`.
//!
//! The pets that players summon are of the same kind, but have no placement: see `world::pets`.
//!
//! TODO: How they look is one setup in one color. What they can hold is only a bow with arrows.

mod bodies;
mod cave_of_alabree;
mod floors;
mod hollow_minions;
mod mukkirs;
mod pets;
mod sludge_lord;

use asheron_rs::enums::{AttackHeight, Command, DamageType, EmoteType, MaterialType};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::f32::consts::FRAC_1_SQRT_2;
use std::sync::Arc;

use crate::bows::{TRAINING_ARROW, YUMI};
use crate::combat::{Damage, NETHER, Swing};
use crate::items::NewItem;
use crate::items::definitions::{
    ACADEMY_STAMP, CHAINMAIL_GIRTH, CHICKEN, DARK_SPECK, DRUDGE_CHARM, Definition, MUD_GOLEM_HEART,
    PEPPERMINT_STICK, PYREAL_MOTE, TAN_RAT_TAIL, WAR_AXE, json_object,
};
use crate::items::own::{Own, Values};
use crate::movement::{Position, run_rate};
use crate::name;
pub use crate::npc_looks::PartRecord as ModelRecord;
use crate::npcs::{
    ANY, CLASS, Column, FIRST_NPC_ID, LAST_NPC_ID, LENGTH, MAX_CLASS, MAX_NAME_LENGTH, PLACEMENTS,
    is_readable, table, table_name,
};
use crate::towns::StartingTown;
use crate::treasure::{self, AllDetails, Amounts, Treasure, TreasureRecord};
use crate::world::chases::{STROLL_SPACE, WALKING_RANGE};
pub(crate) use floors::Floor;
pub use floors::TileRecord;
pub use pets::pets;

/// The most health that a monster can have. In the captures from WintersEbb, it's
/// far less than this.
const MAX_HEALTH: u32 = 1_000_000;
/// The biggest that a monster can be, compared to its setup.
const MAX_SCALE: f32 = 10.0;
/// The highest setup that a monster can have, in meters.
const MAX_HEIGHT: f32 = 100.0;
/// The most that damage can be multiplied by.
const MAX_RESISTANCE: f32 = 10.0;
/// The most damage that an attack can do before anything changes it.
const MAX_DAMAGE: f32 = 100_000.0;
/// The longest that a swing can take at normal speed, in seconds. The slowest one of
/// the monsters here takes less than 2.
const MAX_SWING: f32 = 5.0;
/// The longest that a monster can fall, in seconds. None of the captures took longer.
const MAX_FALL: f32 = 5.0;
/// The farthest that a monster can be from its home. It's how far ACE lets them go unless
/// they have another limit (`HomeRadius` in `Monster_Navigation.cs`).
const MAX_HOME_RADIUS: f32 = 192.0;
/// The fastest that the animation of a monster can be, in m/s.
const MAX_ANIMATION_SPEED: f32 = 20.0;
/// How many ways to attack a monster can have.
const MAX_ATTACKS: usize = 32;
/// How many parts of the body it can have.
const MAX_PARTS: usize = 32;
/// How many spells it can know.
const MAX_SPELLS: usize = 32;
/// How many kinds of items its corpse can hold.
const MAX_DROPS: usize = 32;
/// How many things it can hold: one in each hand.
const MAX_HELD: usize = 2;
/// How many textures it can have. Clients are told the number in one byte.
const MAX_TEXTURES: usize = 255;
/// The same for the body parts that its setup doesn't have
const MAX_MODELS: usize = 255;
/// How many quests can count it.
const MAX_QUESTS: usize = 8;
/// How many things it can do while it's calm.
const MAX_IDLES: usize = 64;
/// How far to each side of its home one of those can take it, in meters. Clients would run
/// a way of more than 15 m, from one corner to the other.
const MAX_OFFSET: f32 = 5.0;
/// The same for a point that it runs to.
const MAX_CROSSING: f32 = 20.0;
/// How long it can take between them, in seconds.
const MAX_PAUSE: f32 = 60.0;
/// The fastest that a monster can turn, in radians per second.
const MAX_TURN_SPEED: f32 = 20.0;
/// The first and the last of the client's commands for attacks without weapons, apart from
/// `Command::SpecialAttack1`.
const ATTACKS: [Command; 2] = [Command::AttackHigh1, Command::AttackLow3];
/// Those for what monsters do while they're calm.
const GESTURES: [Command; 5] = [
    Command::ChestBeat,
    Command::Twitch1,
    Command::Twitch2,
    Command::Twitch3,
    Command::Twitch4,
];

/// A monster as it's stored: a row of `monster_placements` with its definition.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MonsterRecord {
    /// The object's ID, which clients name it by. It's one of those for NPCs, but
    /// no NPC can have the same. 0 for a pet, which has no place either until someone summons it.
    pub id: u32,
    /// Which definition it has.
    pub class: u32,
    pub name: String,
    /// `CreatureType`
    pub kind: u32,
    pub level: u32,
    pub health: u32,
    /// It loses stamina in fights, and only `DrainStamina` needs to know how much.
    pub stamina: u32,
    /// What it can spend on spells. They cost as much as for players.
    pub mana: u32,
    /// How good it is at evading melee attacks, attributes included.
    pub melee_defense: u32,
    /// The same for arrows.
    pub missile_defense: u32,
    /// How good it is at resisting spells
    pub magic_defense: u32,
    /// What the armor of each of its `parts` is multiplied by against bludgeoning, which bare
    /// hands do.
    pub bludgeon_armor: f32,
    /// What bludgeoning damage is multiplied by.
    pub bludgeon_resistance: f32,
    /// The same for slashing.
    pub slash_armor: f32,
    pub slash_resistance: f32,
    /// The same for piercing, which arrows do.
    pub pierce_armor: f32,
    pub pierce_resistance: f32,
    /// The same for the elements. Spells ignore the armor.
    pub fire_armor: f32,
    pub fire_resistance: f32,
    pub cold_armor: f32,
    pub cold_resistance: f32,
    pub acid_armor: f32,
    pub acid_resistance: f32,
    pub electric_armor: f32,
    pub electric_resistance: f32,
    /// How good it is at hitting with what it fights with, attributes included: its bow if
    /// it holds one, and otherwise its body.
    pub melee_attack: u32,
    /// How good it is at War Magic, attributes included.
    pub war_magic: u32,
    /// The attribute that makes its hits stronger. For a monster with a bow, that's
    /// coordination.
    pub strength: u32,
    /// Together with strength, it's a part of how good it is at hitting with its body: see
    /// `Living::attack`.
    pub coordination: u32,
    pub quickness: u32,
    /// How good it is at running, attributes included.
    pub run: u32,
    /// How fast it walks and runs in its animations, in m/s. Its size changes that, and
    /// for running, its skill does too.
    pub walk_speed: f32,
    pub run_speed: f32,
    /// How fast it turns in its animation, in radians per second.
    pub turn_speed: f32,
    /// How wide its setup is from the middle, in meters.
    pub radius: f32,
    /// From how far away it notices players, in meters.
    pub awareness: f32,
    /// How close it runs to a player before it swings, in meters. It's the space
    /// between them.
    pub stops_at: f32,
    /// 1 if it only fights those who attacked it, or 0.
    pub peaceful: u32,
    /// How much experience killing it gives, all in all.
    pub experience: u32,
    /// How long it falls when it dies, in seconds. Then it's gone.
    pub falls_for: f32,
    /// The ways in which it attacks, in the order of their commands. Without any, it
    /// doesn't.
    pub attacks: Vec<AttackRecord>,
    /// The parts of its body, in the order of their numbers.
    pub parts: Vec<PartRecord>,
    /// What it casts sometimes instead of attacking like that, in the order of their
    /// numbers. A monster without any attacks doesn't cast either.
    pub spells: Vec<KnownSpellRecord>,
    /// What its corpse holds, in the order of the classes.
    pub drops: Vec<DropRecord>,
    /// The number of its treasure type, or 0 if its corpse has no random treasure. See
    /// `treasure`.
    pub treasure: u32,
    /// What the mundane part of that can be.
    pub mundane: TreasureRecord,
    /// The same for the plain items, such as weapons, that have no spells.
    pub plain: TreasureRecord,
    /// The same for the magic items, which have spells.
    pub magic: TreasureRecord,
    /// How long it takes until it does one of `idles`, in seconds. It's up to a second more
    /// or less.
    pub idles_every: f32,
    /// What it does every few seconds while it's calm, in the order of their numbers.
    pub idles: Vec<IdleRecord>,
    /// What it has in its hands, in the order of the classes: nothing, or a bow and arrows
    /// for it. With those, it shoots at players instead of any of its `attacks`.
    pub holds: Vec<HoldRecord>,
    /// The quests that count how many of these someone killed, in the order of their names.
    pub quests: Vec<KillQuestRecord>,
    /// What the client shows when the monster is selected, without the 0x06000000
    /// that such IDs start with.
    pub icon: u32,
    /// Its body, how that moves and sounds, and the effects that it can have.
    pub setup: u32,
    pub motions: u32,
    pub sounds: u32,
    pub effects: u32,
    /// How high its setup is, in meters.
    pub height: f32,
    /// How big it is, compared to its setup.
    pub scale: f32,
    /// The palette that its setup has, and the one to use instead. 0 for a
    /// monster in its setup's own colors.
    pub base_palette: u32,
    pub palette: u32,
    /// How transparent it is, from 0 to 1.
    pub translucency: f32,
    /// In the order of the parts, and then of the old textures.
    pub textures: Vec<TextureRecord>,
    /// The body parts that its setup doesn't have, in the order of their numbers. The models are
    /// without the 0x01000000 that they start with.
    pub models: Vec<ModelRecord>,
    /// The landblock in the upper half, and the cell in the lower one.
    pub cell: u32,
    /// In meters from the landblock's southwest corner.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Which way it faces, as the W and Z of a quaternion. The others are 0.
    pub qw: f32,
    pub qz: f32,
    /// How long it stays away after it fell, in seconds.
    pub respawn: u32,
    /// How far it goes from this place, in meters. The server doesn't know where walls,
    /// trees and hills are, so this has to be open and flat ground. With 0, it stays where
    /// it is, and only fights those whom it can reach from there.
    ///
    /// One with a bow always stays where it is. This is how far away a player can get
    /// before it gives them up.
    pub home_radius: f32,
    /// The number of the floor that it can walk on in a dungeon, or 0. With that, it goes after
    /// players anywhere on it, and leaves all others alone unless they attack it.
    pub floor: u32,
    /// What that floor consists of, in the order of the rooms.
    pub tiles: Vec<TileRecord>,
}

/// A quest that counts kills, as it's stored: a row of `monster_quests` with the limit of
/// that quest.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct KillQuestRecord {
    pub quest: String,
    /// 1 if a kill begins the quest for whoever hasn't got it yet, and players read nothing
    /// about any of them, or 0.
    pub silent: u32,
    /// How many it asks for, or 0 if there's no such quest or it has no limit.
    pub max_solves: u32,
}

/// A quest that counts how many of one kind of monster someone killed.
#[derive(Debug, PartialEq)]
pub(crate) struct KillQuest {
    pub(crate) name: String,
    /// How many it asks for. It doesn't count any more than that.
    pub(crate) goal: u32,
    /// Whether it begins with the first kill, and players read nothing about it.
    pub(crate) is_silent: bool,
    /// What the player reads about several of these monsters.
    plural: String,
}

impl KillQuest {
    /// What a player reads who killed this many so far, as in the captures.
    pub(crate) fn describe(&self, kills: u32) -> Option<String> {
        if self.is_silent {
            return None;
        }
        let Self { goal, plural, .. } = self;
        let rest = match kills >= *goal {
            true => "Your task is complete!".into(),
            false => format!("You must kill {goal} to complete your task."),
        };
        Some(format!("You have killed {kills} {plural}! {rest}"))
    }
}

/// A way in which a monster attacks, as it's stored: a row of `monster_attacks`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AttackRecord {
    /// The client's command for the animation, without its class.
    pub command: u32,
    /// `AttackHeight` for which the monster picks this. Each height that it has is
    /// as likely.
    pub height: u32,
    /// `AttackHeight` of where it hits players.
    pub target_height: u32,
    /// When the hit lands and when the swing ends, in seconds at normal speed.
    pub lands: f32,
    pub lasts: f32,
    /// The most that it does before anything changes it, and how much of that is
    /// random.
    pub damage: f32,
    pub variance: f32,
    /// `DamageType`
    pub kind: u32,
}

/// A spell that a monster casts, as it's stored: a row of `monster_spells`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct KnownSpellRecord {
    /// Its number in `spells`. So far, monsters can only cast those that throw a bolt or drain
    /// stamina.
    pub spell: u16,
    /// How likely the monster casts it whenever it could attack, from 0 to 1. It tries one
    /// spell after the other.
    pub chance: f32,
    /// When the bolt leaves or the drain works, and when the monster can go on, in seconds.
    pub lands: f32,
    pub lasts: f32,
}

/// A part of a monster's body, as it's stored: a row of `monster_parts`.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct PartRecord {
    /// The number that ACE World has for it (`CombatBodyPart` in ACE).
    pub part: u32,
    pub armor: u32,
    /// How likely a hit lands there, compared to the other parts, for each height of attacks
    /// from the front.
    pub high: f32,
    pub medium: f32,
    pub low: f32,
    /// The same from behind
    pub high_behind: f32,
    pub medium_behind: f32,
    pub low_behind: f32,
}

impl PartRecord {
    fn chances(&self) -> [f32; 6] {
        [
            self.high,
            self.medium,
            self.low,
            self.high_behind,
            self.medium_behind,
            self.low_behind,
        ]
    }

    fn chance(&self, height: &AttackHeight, is_in_front: bool) -> f64 {
        let chance = match (height, is_in_front) {
            (AttackHeight::High, true) => self.high,
            (AttackHeight::Medium, true) => self.medium,
            (AttackHeight::Low, true) => self.low,
            (AttackHeight::High, false) => self.high_behind,
            (AttackHeight::Medium, false) => self.medium_behind,
            (AttackHeight::Low, false) => self.low_behind,
        };
        chance.into()
    }
}

/// A texture of a monster that its setup doesn't have, as it's stored: a row of
/// `monster_textures`. The IDs are without the 0x05000000 that they start with.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TextureRecord {
    /// The part of the body that it's on.
    pub part: u8,
    /// The one that it replaces.
    pub old: u32,
    pub new: u32,
}

/// What a monster can do while it's calm, as it's stored: a row of `monster_idles`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct IdleRecord {
    /// Only tells the rows of a class apart.
    pub number: u32,
    /// Which of the other columns count: `EmoteType::MotionEmoteType` for `command`,
    /// `TurnEmoteType` for `heading` or `MoveEmoteType` for `x` and `y`.
    pub kind: u32,
    /// How likely it is each time. If all of them together are less than 1, the monster
    /// does nothing the rest of the time.
    pub chance: f32,
    /// The client's command for a gesture, without its class.
    pub command: u32,
    /// In degrees clockwise from north.
    pub heading: f32,
    /// The point to go toward, in meters to the right and ahead of its home. If that's too
    /// far to walk, it runs there and back.
    pub x: f32,
    pub y: f32,
}

/// What a monster can do while it's calm.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Idle {
    Gesture(Command),
    /// Turn to this many degrees clockwise from north.
    Turn(f32),
    /// Go toward a point this many meters to the right and ahead of its home.
    Move([f32; 2]),
    /// The same for a point that's too far away to walk there. The next time, it goes back.
    Cross([f32; 2]),
}

impl IdleRecord {
    /// Whether clients have a monster with this radius run there, if it's too far to walk.
    fn fits(&self, radius: f32) -> bool {
        let runs = WALKING_RANGE + STROLL_SPACE + radius;
        !matches!(self.idle(), Some((_, Idle::Cross([x, y]))) if x.hypot(y) <= runs)
    }

    /// `None` if clients couldn't be told about it, or it makes no sense.
    fn idle(&self) -> Option<(f32, Idle)> {
        const GESTURE: u32 = EmoteType::MotionEmoteType as u32;
        const TURN: u32 = EmoteType::TurnEmoteType as u32;
        const MOVE: u32 = EmoteType::MoveEmoteType as u32;
        let is_within = |meters: f32| self.x.abs() <= meters && self.y.abs() <= meters;
        let idle = match self.kind {
            GESTURE => {
                let mut gestures = GESTURES.into_iter();
                Idle::Gesture(gestures.find(|it| it.clone() as u32 == self.command)?)
            }
            TURN if (0.0..360.0).contains(&self.heading) => Idle::Turn(self.heading),
            MOVE if is_within(MAX_OFFSET) => Idle::Move([self.x, self.y]),
            MOVE if is_within(MAX_CROSSING) && self.x.hypot(self.y) > WALKING_RANGE => {
                Idle::Cross([self.x, self.y])
            }
            _ => return None,
        };
        (0.0..=1.0)
            .contains(&self.chance)
            .then_some((self.chance, idle))
    }
}

/// What a monster leaves in its corpse, as it's stored: a row of `monster_drops`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DropRecord {
    /// The class of the item.
    pub item: u32,
    /// At least and at most this many, in one stack. Each number is as likely.
    pub least: u32,
    pub most: u32,
    /// How likely it is there, from 0 to 1. Each row of a monster has a chance of its own.
    pub chance: f32,
    /// What makes it different from others of its class, as text like that in the
    /// column of the same name in `items`. Empty if it's what its definition says.
    pub own_values: String,
}

/// Something that a monster holds, as it's stored: a row of `monster_holds`. It never leaves
/// it, so nobody can get it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct HoldRecord {
    /// The class of the item.
    pub item: u32,
}

/// What a monster leaves in its corpse.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Drop {
    item: u32,
    amounts: Amounts,
    chance: f32,
    own: Option<Own>,
    /// What one of them weighs. 0 until `Monster::weigh_drops`.
    burden: u32,
}

impl DropRecord {
    /// A single item that's there with this chance.
    fn trophy(item: u32, chance: f32) -> Self {
        Self {
            item,
            least: 1,
            most: 1,
            chance,
            own_values: String::new(),
        }
    }

    /// `None` if it makes no sense.
    fn drop(&self) -> Option<Drop> {
        let amounts = Amounts::new(self.least, self.most)?;
        let own = match &*self.own_values {
            "" => None,
            // Items in stacks can't have any.
            _ if self.most > 1 => return None,
            text => Some(Own::parse(&text.into())?),
        };
        (0.0..=1.0).contains(&self.chance).then_some(Drop {
            item: self.item,
            amounts,
            chance: self.chance,
            own,
            burden: 0,
        })
    }
}

impl Drop {
    /// `roll` is from 0 to 1, without 1.
    fn item(&self, roll: f64) -> NewItem {
        NewItem {
            own: self.own.clone(),
            ..NewItem::new(self.item, self.amounts.roll(roll))
        }
    }
}

/// A way in which a monster attacks.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Attack {
    pub(crate) swing: Swing,
    pub(crate) height: AttackHeight,
    pub(crate) target_height: AttackHeight,
    pub(crate) damage: Damage,
    pub(crate) kind: DamageType,
}

impl AttackRecord {
    /// `None` if clients couldn't be told about it, or it makes no sense.
    fn attack(&self) -> Option<Attack> {
        let command = u16::try_from(self.command).ok()?;
        let [first, last] = ATTACKS.map(|command| command as u16);
        let kind = DamageType::from_bits(self.kind)?;
        let is_special = command == Command::SpecialAttack1 as u16;
        let fits = (is_special || (first..=last).contains(&command))
            && kind.bits().is_power_of_two()
            && self.lands >= 0.0
            && self.lands <= self.lasts
            && (0.1..=MAX_SWING).contains(&self.lasts)
            && (0.0..=MAX_DAMAGE).contains(&self.damage)
            && (0.0..=1.0).contains(&self.variance);
        fits.then_some(Attack {
            swing: Swing {
                command: Command::try_from(command).ok()?,
                lands: self.lands.into(),
                lands_again: None,
                lasts: self.lasts.into(),
            },
            height: AttackHeight::try_from(self.height).ok()?,
            target_height: AttackHeight::try_from(self.target_height).ok()?,
            damage: Damage {
                most: self.damage,
                variance: self.variance,
            },
            kind,
        })
    }
}

impl KnownSpellRecord {
    /// Whether it makes sense.
    fn fits(&self) -> bool {
        (0.0..=1.0).contains(&self.chance)
            && self.lands >= 0.0
            && self.lands <= self.lasts
            && (0.1..=MAX_SWING).contains(&self.lasts)
    }
}

/// What a monster has against one kind of damage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Protection {
    /// What the armor of each part of the body is multiplied by.
    pub(crate) armor: f32,
    /// What the damage is multiplied by.
    pub(crate) resistance: f32,
}

/// How a monster gets around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Legs {
    /// In m/s, all in all.
    pub(crate) walk_speed: f64,
    pub(crate) run_speed: f64,
    /// In radians per second
    pub(crate) turn_speed: f64,
    /// How much faster it runs than its animation, as clients are told.
    pub(crate) run_rate: f32,
    /// How wide it is from the middle.
    pub(crate) radius: f64,
    pub(crate) awareness: f32,
    pub(crate) stops_at: f32,
    pub(crate) home_radius: f32,
}

/// A monster that clients can be told about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Monster {
    pub(crate) id: u32,
    pub(crate) class: u32,
    pub(crate) name: String,
    pub(crate) kind: u32,
    pub(crate) level: u32,
    pub(crate) max_health: u32,
    pub(crate) max_stamina: u32,
    pub(crate) max_mana: u32,
    pub(crate) melee_defense: u32,
    pub(crate) missile_defense: u32,
    pub(crate) magic_defense: u32,
    /// Against bludgeoning
    bludgeon: Protection,
    slash: Protection,
    pierce: Protection,
    fire: Protection,
    cold: Protection,
    acid: Protection,
    electric: Protection,
    parts: Vec<PartRecord>,
    pub(crate) melee_attack: u32,
    pub(crate) war_magic: u32,
    pub(crate) strength: u32,
    pub(crate) coordination: u32,
    pub(crate) quickness: u32,
    pub(crate) legs: Legs,
    pub(crate) experience: u32,
    pub(crate) falls_for: f32,
    pub(crate) respawn: u32,
    pub(crate) attacks: Vec<Attack>,
    pub(crate) spells: Vec<KnownSpellRecord>,
    drops: Vec<Drop>,
    /// The mundane part, the plain items and the magic ones
    treasure: Option<[Treasure; 3]>,
    /// Each with how likely it is
    idles: Vec<(f32, Idle)>,
    /// `MonsterRecord::idles_every`
    pub(crate) idles_every: f64,
    /// Whether it only fights those who attacked it.
    pub(crate) is_peaceful: bool,
    /// The classes of what it holds.
    pub(crate) holds: Vec<u32>,
    pub(crate) quests: Vec<Arc<KillQuest>>,
    pub(crate) icon: u32,
    pub(crate) setup: u32,
    pub(crate) motions: u32,
    pub(crate) sounds: u32,
    pub(crate) effects: u32,
    pub(crate) height: f32,
    pub(crate) scale: f32,
    /// The setup's palette, and the one to use instead.
    pub(crate) colors: Option<[u32; 2]>,
    pub(crate) translucency: f32,
    pub(crate) textures: Vec<TextureRecord>,
    pub(crate) models: Vec<ModelRecord>,
    pub(crate) position: Position,
    /// The floor that it can walk on, if it's in a dungeon.
    pub(crate) floor: Option<Floor>,
}

/// What a pet is called, as in the captures.
pub(crate) fn pet_name(owner: &str, kind: &str) -> String {
    format!("{owner}'s {kind}")
}

impl MonsterRecord {
    /// The kind of a pet, which gets its ID and its place when someone summons one. The name of
    /// its owner comes before its own then, so that has to be shorter than for others.
    pub(crate) fn pet(self) -> Option<Monster> {
        let longest = pet_name(&"a".repeat(name::MAX_LENGTH), &self.name);
        if longest.len() > MAX_NAME_LENGTH {
            return None;
        }
        let Position { cell, origin, .. } = StartingTown::Holtburg.position();
        let [x, y, z] = origin;
        let somewhere = Self {
            id: FIRST_NPC_ID,
            cell,
            x,
            y,
            z,
            qw: 1.0,
            qz: 0.0,
            respawn: 1,
            home_radius: 0.0,
            floor: 0,
            ..self
        };
        somewhere.monster()
    }

    /// `None` if clients couldn't be told about it, or it couldn't live.
    pub(crate) fn monster(self) -> Option<Monster> {
        let origin = [self.x, self.y, self.z];
        let position = Position::new(self.cell, origin, [self.qw, 0.0, 0.0, self.qz])?;
        let floor = match self.floor {
            0 => None,
            _ => Some(Floor::around(&position, self.tiles)?),
        };
        let walks = self.home_radius > 0.0 || floor.is_some();
        let resistances = [
            self.bludgeon_resistance,
            self.slash_resistance,
            self.pierce_resistance,
            self.fire_resistance,
            self.cold_resistance,
            self.acid_resistance,
            self.electric_resistance,
        ];
        let armors = [
            self.bludgeon_armor,
            self.slash_armor,
            self.pierce_armor,
            self.fire_armor,
            self.cold_armor,
            self.acid_armor,
            self.electric_armor,
        ];
        let is_chance = |chance: &f32| (0.0..=1.0).contains(chance);
        let mut chances = self.parts.iter().flat_map(PartRecord::chances);
        let fits = (FIRST_NPC_ID..=LAST_NPC_ID).contains(&self.id)
            && self.class <= MAX_CLASS
            && (1..=MAX_NAME_LENGTH).contains(&self.name.len())
            && is_readable(&self.name)
            && (1..=MAX_HEALTH).contains(&self.health)
            && resistances.iter().all(|it| (0.0..=MAX_RESISTANCE).contains(it))
            && armors.iter().all(|it| (0.0..=MAX_RESISTANCE).contains(it))
            && self.parts.len() <= MAX_PARTS
            && chances.all(|it| is_chance(&it))
            && (0.0..=MAX_FALL).contains(&self.falls_for)
            && self.respawn > 0
            && (0.0..=MAX_ANIMATION_SPEED).contains(&self.walk_speed)
            && (0.0..=MAX_ANIMATION_SPEED).contains(&self.run_speed)
            && (0.0..=MAX_HEIGHT).contains(&self.radius)
            && (0.0..=MAX_HOME_RADIUS).contains(&self.awareness)
            && (0.0..=MAX_HOME_RADIUS).contains(&self.stops_at)
            && (0.0..=MAX_HOME_RADIUS).contains(&self.home_radius)
            // Those who go anywhere have to get there, and back.
            && (!walks || self.walk_speed > 0.0 && self.run_speed > 0.0 && self.turn_speed > 0.0)
            // Indoors, there are walls.
            && (self.home_radius == 0.0 || !position.is_indoors())
            && (0.0..=MAX_TURN_SPEED).contains(&self.turn_speed)
            && self.peaceful <= 1
            && (2.0..=MAX_PAUSE).contains(&self.idles_every)
            && self.idles.iter().all(|idle| idle.fits(self.radius * self.scale))
            && self.idles.len() <= MAX_IDLES
            && self.attacks.len() <= MAX_ATTACKS
            && self.spells.len() <= MAX_SPELLS
            && self.spells.iter().all(KnownSpellRecord::fits)
            && self.textures.len() <= MAX_TEXTURES
            && self.models.len() <= MAX_MODELS
            && (0.0..=MAX_HEIGHT).contains(&self.height)
            && self.drops.len() <= MAX_DROPS
            && self.holds.len() <= MAX_HELD
            && self.quests.len() <= MAX_QUESTS
            && self.quests.iter().all(|it| it.max_solves > 0)
            && is_chance(&self.translucency)
            && self.scale > 0.0
            && self.scale <= MAX_SCALE;
        let attacks = self.attacks.iter().map(AttackRecord::attack);
        let attacks: Option<Vec<Attack>> = attacks.collect();
        let attacks = attacks?;
        let drops = self.drops.iter().map(DropRecord::drop);
        let drops: Option<Vec<Drop>> = drops.collect();
        let drops = drops?;
        let treasure = match self.treasure {
            0 => None,
            _ => Some([
                self.mundane.treasure()?,
                self.plain.treasure()?,
                self.magic.magic()?,
            ]),
        };
        let idles = self.idles.iter().map(IdleRecord::idle);
        let idles: Option<Vec<(f32, Idle)>> = idles.collect();
        let idles = idles?;
        // TODO: Some of retail's monsters had another plural, such as Blood Shreth.
        let plural = format!("{}s", self.name);
        let quests = self.quests.into_iter().map(|it| {
            Arc::new(KillQuest {
                name: it.quest,
                goal: it.max_solves,
                is_silent: it.silent == 1,
                plural: plural.clone(),
            })
        });
        let quests = quests.collect();
        let colors = [self.base_palette, self.palette];
        let run_rate = run_rate(self.run);
        let legs = Legs {
            walk_speed: f64::from(self.walk_speed * self.scale),
            run_speed: f64::from(self.run_speed * run_rate * self.scale),
            turn_speed: self.turn_speed.into(),
            run_rate,
            radius: f64::from(self.radius * self.scale),
            awareness: self.awareness,
            stops_at: self.stops_at,
            home_radius: self.home_radius,
        };
        let protection = |armor, resistance| Protection { armor, resistance };
        fits.then(|| Monster {
            id: self.id,
            class: self.class,
            name: self.name,
            kind: self.kind,
            level: self.level,
            max_health: self.health,
            max_stamina: self.stamina,
            max_mana: self.mana,
            melee_defense: self.melee_defense,
            missile_defense: self.missile_defense,
            magic_defense: self.magic_defense,
            bludgeon: protection(self.bludgeon_armor, self.bludgeon_resistance),
            slash: protection(self.slash_armor, self.slash_resistance),
            pierce: protection(self.pierce_armor, self.pierce_resistance),
            fire: protection(self.fire_armor, self.fire_resistance),
            cold: protection(self.cold_armor, self.cold_resistance),
            acid: protection(self.acid_armor, self.acid_resistance),
            electric: protection(self.electric_armor, self.electric_resistance),
            parts: self.parts,
            melee_attack: self.melee_attack,
            war_magic: self.war_magic,
            strength: self.strength,
            coordination: self.coordination,
            quickness: self.quickness,
            legs,
            experience: self.experience,
            falls_for: self.falls_for,
            respawn: self.respawn,
            attacks,
            spells: self.spells,
            drops,
            treasure,
            idles,
            idles_every: self.idles_every.into(),
            is_peaceful: self.peaceful == 1,
            holds: self.holds.iter().map(|held| held.item).collect(),
            quests,
            icon: self.icon,
            setup: self.setup,
            motions: self.motions,
            sounds: self.sounds,
            effects: self.effects,
            height: self.height,
            scale: self.scale,
            colors: (!colors.contains(&0)).then_some(colors),
            translucency: self.translucency,
            textures: self.textures,
            models: self.models,
            position,
            floor,
        })
    }
}

/// TODO: These are temporary, until there's data for real ones. The first two live on the plain
/// north-northwest of where new characters arrive in Holtburg, about 290 m away. The ground
/// there is flat for 24 m around each, according to client_cell_1.dat, and nothing is in the
/// way, according to the client. Closer to the town, there's no such place. What they're
/// like is from retail captures. How well they fight is from ACE World 0.9.296.
///
/// The ways to attack, their heights and how long they take are from the client's
/// combat and motion tables, and fit the captures. There, skulkers hit players low
/// even with those for high ones. TODO: No capture shows where a rat hits someone, so
/// that's the height of its attack.
///
/// How high and wide they are is from their setups in client_portal.dat, and how fast their
/// animations are from its motion tables. With that and the skill from ACE World, a
/// skulker runs 5.4 m/s and walks 0.84 m/s, as in the captures. From how far away they
/// notice someone is from ACE World too. They stop at the shortest distance that retail told
/// clients in the captures: up to 2.7 m for skulkers and 4.7 m for Tan Rats, by chance.
///
/// The experience is from ACE World, and Drudge Skulkers gave as much in the captures.
/// How long they fall is from the motion tables, and fits the captures.
///
/// How long they stay away counts from when the corpse appears. ACE World's generators have a
/// delay for that, and an interval at which ACE looks whether it's over. There, the looks go on
/// all the time, so the wait for the next one is chance. In the captures, they began when the first
/// monster of a group fell: in a house west of Holtburg, all 24 Hollow Minions that came back did so
/// within 0.2 seconds of such a look. So a monster on its own takes its delay, rounded up to whole
/// looks. Only the first of these times is captured. The others are ACE World's by that rule:
///
/// - The Chicken: 180 seconds, which it took twice in the captures. ACE World has the same delay.
/// - Chicken: a delay of 210 and a look every 60, so 240. In the captures, one took at most 322.6,
///   and a Black Rabbit with the same delay took 240.0.
/// - Drudge Skulker: 300, the delay of the generator that ACE World has at this place, with a look
///   every 60. It has no Tan Rat, which gets the same time.
/// - Small Shadow Child: 1,200, the delay of the generator there, with a look every 60.
/// - Mud Golem: 300, which is the interval. The one in the capture stood 7 m from a Mud Golem
///   Sludge Lord, and in ACE World, those have up to 8 golems around them, with a delay of 10. So in
///   ACE, one is back after 10 to 310 seconds, but by retail's rule after 300. In the capture, one that
///   had died next to that Sludge Lord wasn't back after about 160.
///
/// TODO: Outdoors, retail put a monster of another kind there after a minute, most of the time.
/// See `docs/server/left-out.md`.
///
/// How often a corpse has a trophy is from ACE World, unless there's a note. Pyreals and other
/// mundane things are part of the random treasure, see `treasure`. The treasure types are ACE
/// World's too, unless there's a note. Of 307 corpses of Drudge Skulkers in the captures, 29 had a
/// Peppermint Stick, 7 a Drudge Charm and 6 an Academy Stamp, which fits ACE World. 300
/// had one to three items with workmanship. TODO: Here, all have the same two of those, as
/// there are no random ones yet. Only one corpse of a Tan Rat was opened, and had two such
/// items, so its treasure type isn't confirmed.
///
/// The Mud Golem lives about 1.8 km west-southwest of there, where retail captures show
/// one. The trees and rocks around it are 13.8 m away or more, and up to 12 m away, the
/// ground is at most 0.75 m higher or lower. Of the 54 corpses that players opened,
/// 4 had a Mud Golem Heart, and none a Pyreal Mote, which is much rarer. TODO: One had
/// a Muddy Towel, which 3 of 100 have in ACE World. It isn't here yet, as only a part of its
/// palette changes, which `Clothing::describe` can't do for such items.
///
/// Its looks are from the captures too, and so is what it does to cast, and how long that
/// takes, which its motion table has as well. How often it casts is from ACE World: 6% for
/// each spell, and 2% for Shock Wave II. In the captures, 37 of 268 attacks up close were
/// spells, and all four kinds are named there. How good it is at War Magic is from ACE World too,
/// with ACE's formula: 30, and a quarter of 120 for its focus and self. Its Life Magic, which the
/// drain needs, is the same.
///
/// How much stamina and mana they have is from ACE World. Those of the Mud Golem, the Sludge Lord
/// and the Small Shadow Child were the same in the captures, whenever a player examined one well
/// enough: 373 times.
///
/// The gestures and what the chicken does are from ACE World, with the same chances. The 54
/// chickens in the captures did all of that too, every 4 to 6 seconds. Only about a quarter
/// of it was moves there, not three tenths. The chicken lives where one did in a capture from
/// Thistledown, 273 m south of where new characters arrive. The ground there is flat, and
/// nothing is in the way for 8 m. It's from the same capture which way it looks, which counts
/// for where it goes. No capture shows a chicken that fights. It stops at ACE's distance, and
/// TODO: where it hits someone is the height of its attack. 20 of the 26 corpses that players
/// opened had a Chicken to eat, and the rest nothing. TODO: In ACE World, 5 of 100 also have a
/// Whole Chicken, which isn't here for the same reason as the towel.
///
/// The Chicken lives where ACE World has it, and where the captures from four servers show
/// it. The ground is flat for 20 m around its home. The trees next to its way are 4 m away or
/// more, and those next to the circle where it may go are more than a meter outside. It looks
/// the same as the other chicken in the captures. ACE World gives both the same attributes,
/// health, armor, defenses and attacks, but this one is worth 30 experience, and its skill
/// at attacking is 25 instead of 40, plus 3 from its attributes with ACE's formula. Where it
/// runs, how fast and how often is from the captures: 78 times in about 226 beats of 10
/// seconds. In all others that could be seen, it made the same gesture. ACE World has it
/// cross less far, and gives it a second gesture. All 5 corpses that players opened were empty,
/// and ACE World has nothing for them.
///
/// The Small Shadow Child stands about 1.2 km north-northeast of where new characters arrive,
/// at the place where a capture shows one with a bow. The nearest tree is 13 m away. Its
/// level, its health and its attributes were the same in the captures as in ACE World, so
/// the rest of how well it fights is from there: its skill with a bow is 80, and half of its
/// coordination of 80. That one has no bow in ACE World, though. In the captures, 17 of 38
/// had this Yumi and an Arrow, and others had other bows, or none.
///
/// The number of that Arrow was 47057, which ACE World doesn't have, so nobody knows how much
/// damage it did. The one here has the same name, model and icon, and the damage of ACE's
/// ordinary arrows.
///
/// From how far away it notices players is from ACE World: 17 m. In the captures, most of
/// them went on until the player was 25 to 30 m away. TODO: Some of them had an elemental bow,
/// or only fists, and took to those after their arrows had hit something else. Of the 45 corpses
/// that players opened, 7 had a Dark Speck. ACE World has the speck in 1 of 100, which doesn't
/// fit that. The treasure type isn't ACE World's 465 either: 44 of them had two or three random
/// items instead of one, and 17 of their 23 mundane things can't come from that type. All fit 453.
///
/// All 334 in the captures were half transparent. They cast these five bolts, and ACE World has 3%
/// for each. Their War Magic is from there too: 34, and a quarter of 80 for their focus and self.
/// With a bow in the hand, the bolt left 1.92 seconds after the cast began, and the next thing that
/// they did came 3.84 seconds later. The last 1.4 of those are the pause that they make before
/// each shot. TODO: ACE World has some more spells for them, with about 1% each. One capture has
/// Drain Stamina Other I.
pub fn temporary() -> [MonsterRecord; 6] {
    let [high, medium, low] =
        [AttackHeight::High, AttackHeight::Medium, AttackHeight::Low].map(|height| height as u32);
    let fist = |command: Command, height, target_height, lands, lasts| AttackRecord {
        command: command as u32,
        height,
        target_height,
        lands,
        lasts,
        damage: 2.0,
        variance: 0.75,
        kind: DamageType::BLUDGEONING.bits(),
    };
    let kick = AttackRecord {
        damage: 3.0,
        ..fist(Command::AttackLow1, low, low, 0.433, 1.333)
    };
    let bite = |command, height| AttackRecord {
        kind: DamageType::PIERCING.bits(),
        ..fist(command, height, height, 0.2, 1.833)
    };
    let always = |item, values| DropRecord {
        own_values: Own::new(values).map_or(String::new(), |own| own.text().to_string()),
        ..DropRecord::trophy(item, 1.0)
    };
    // Retail rolled what each had. These were in the corpses of two others.
    let girth = Values {
        value: Some(2030),
        armor: Some(130),
        material: Some(MaterialType::Steel as u32),
        workmanship: Some(3),
        ..Values::default()
    };
    let axe = Values {
        value: Some(583),
        burden: Some(700),
        damage: Some(16),
        melee_defense: Some(2),
        attack: Some(4),
        material: Some(MaterialType::Pine as u32),
        workmanship: Some(5),
        ..Values::default()
    };
    let gesture = |command: Command, chance| IdleRecord {
        kind: EmoteType::MotionEmoteType as u32,
        chance,
        command: command as u32,
        ..IdleRecord::default()
    };
    let drudge = MonsterRecord {
        id: 0x7EDE_E100,
        class: 7,
        name: "Drudge Skulker".into(),
        kind: 3, // Drudge
        level: 8,
        health: 42,
        stamina: 80,
        mana: 15,
        melee_defense: 72,
        missile_defense: 55,
        magic_defense: 9,
        bludgeon_armor: 1.1,
        bludgeon_resistance: 0.66,
        slash_armor: 0.9,
        slash_resistance: 0.86,
        pierce_armor: 1.0,
        pierce_resistance: 0.75,
        fire_armor: 0.6,
        fire_resistance: 1.42,
        cold_armor: 0.6,
        cold_resistance: 1.42,
        acid_armor: 1.0,
        acid_resistance: 0.75,
        electric_armor: 0.36,
        electric_resistance: 1.42,
        parts: bodies::upright([3, 7, 7, 5, 7, 5, 5, 5, 5]),
        melee_attack: 58,
        war_magic: 0,
        strength: 70,
        coordination: 90,
        quickness: 110,
        run: 150,
        walk_speed: 0.879,
        run_speed: 2.625,
        turn_speed: 4.5,
        radius: 0.6166,
        awareness: 10.0,
        stops_at: 1.1,
        peaceful: 0,
        experience: 1000,
        falls_for: 1.333,
        attacks: vec![
            fist(Command::AttackHigh1, high, low, 0.467, 1.233),
            fist(Command::AttackMed1, medium, medium, 0.467, 0.767),
            kick,
            fist(Command::AttackMed2, medium, medium, 0.3, 0.9),
        ],
        spells: Vec::new(),
        drops: vec![
            always(CHAINMAIL_GIRTH, girth),
            DropRecord::trophy(DRUDGE_CHARM, 0.02),
            DropRecord::trophy(PEPPERMINT_STICK, 0.1),
            DropRecord::trophy(ACADEMY_STAMP, 0.03),
            always(WAR_AXE, axe),
        ],
        treasure: 453,
        mundane: treasure::mundane(453),
        plain: treasure::plain(453),
        magic: treasure::magic(453),
        idles_every: 5.0,
        idles: numbered(vec![
            gesture(Command::Twitch4, 0.025),
            gesture(Command::Twitch3, 0.045),
            gesture(Command::Twitch2, 0.025),
            gesture(Command::Twitch1, 0.005),
        ]),
        holds: Vec::new(),
        quests: Vec::new(),
        icon: 0x1035,
        setup: 0x0200_07DD,
        motions: 0x0900_0008,
        sounds: 0x2000_0007,
        effects: 0x3400_001A,
        height: 1.5295,
        scale: 0.95,
        base_palette: 0x0400_0F6C,
        palette: 0x0400_0F71,
        translucency: 0.0,
        textures: Vec::new(),
        models: Vec::new(),
        cell: 0xA8B5_0034,
        x: 150.0,
        y: 84.0,
        z: 28.005,
        // To the southeast, where the town is
        qw: 0.385027,
        qz: -0.922905,
        respawn: 300,
        home_radius: 24.0,
        floor: 0,
        tiles: Vec::new(),
    };
    let rat = MonsterRecord {
        id: 0x7EDE_E101,
        class: 4131,
        name: "Tan Rat".into(),
        kind: 10, // Rat
        level: 8,
        health: 15,
        stamina: 115,
        mana: 15,
        melee_defense: 33,
        missile_defense: 45,
        magic_defense: 22,
        bludgeon_armor: 0.5,
        bludgeon_resistance: 1.6,
        slash_armor: 1.0,
        slash_resistance: 0.6,
        pierce_armor: 0.5,
        pierce_resistance: 1.6,
        fire_armor: 0.4,
        fire_resistance: 2.1,
        cold_armor: 1.0,
        cold_resistance: 0.6,
        acid_armor: 0.8,
        acid_resistance: 0.85,
        electric_armor: 0.8,
        electric_resistance: 0.85,
        parts: bodies::rat(),
        melee_attack: 27,
        strength: 15,
        coordination: 20,
        quickness: 20,
        run: 40,
        walk_speed: 1.25,
        run_speed: 2.922,
        turn_speed: 3.0,
        radius: 0.2786,
        awareness: 16.0,
        stops_at: 2.6,
        falls_for: 2.0,
        attacks: vec![
            bite(Command::AttackHigh1, high),
            bite(Command::AttackMed1, medium),
            bite(Command::AttackLow1, low),
        ],
        drops: vec![DropRecord::trophy(TAN_RAT_TAIL, 0.15)],
        treasure: 459,
        mundane: treasure::mundane(459),
        plain: treasure::plain(459),
        magic: treasure::magic(459),
        idles_every: 5.0,
        idles: numbered(vec![
            gesture(Command::Twitch1, 0.1),
            gesture(Command::Twitch2, 0.075),
        ]),
        icon: 0x103B,
        setup: 0x0200_003D,
        motions: 0x0900_000E,
        sounds: 0x2000_000F,
        effects: 0x3400_0023,
        height: 0.394,
        scale: 2.5,
        base_palette: 0x0400_01B4,
        palette: 0x0400_0AEE,
        y: 72.0,
        ..drudge.clone()
    };
    let punch = |command, height, lands, lasts| AttackRecord {
        damage: 15.0,
        ..fist(command, height, height, lands, lasts)
    };
    let mud = |part, old, new| TextureRecord { part, old, new };
    let limbs = [1, 2, 4, 5, 7, 8, 9, 11, 12].map(|part| mud(part, 0x18BC, 0x18B9));
    let golem = MonsterRecord {
        id: 0x7EDE_E102,
        class: 200,
        name: "Mud Golem".into(),
        kind: 13, // Golem
        level: 8,
        health: 61,
        stamina: 121,
        mana: 100,
        melee_defense: 13,
        missile_defense: 28,
        magic_defense: 49,
        bludgeon_armor: 0.79,
        bludgeon_resistance: 0.83,
        slash_armor: 0.79,
        slash_resistance: 0.83,
        pierce_armor: 0.79,
        pierce_resistance: 0.83,
        fire_armor: 0.7,
        fire_resistance: 1.0,
        cold_armor: 0.8,
        cold_resistance: 1.0,
        acid_armor: 0.17,
        acid_resistance: 0.33,
        electric_armor: 0.79,
        electric_resistance: 0.83,
        parts: bodies::upright([50; 9]),
        melee_attack: 38,
        war_magic: 60,
        strength: 80,
        coordination: 20,
        quickness: 20,
        run: 30,
        walk_speed: 1.48,
        run_speed: 2.5653,
        turn_speed: 3.0,
        radius: 0.7778,
        awareness: 13.0,
        stops_at: 1.1,
        falls_for: 2.133,
        attacks: vec![
            punch(Command::AttackHigh1, high, 0.633, 1.667),
            punch(Command::AttackMed1, medium, 0.7, 1.667),
            punch(Command::AttackLow1, low, 0.567, 1.867),
            punch(Command::AttackHigh2, high, 0.7, 1.5),
            punch(Command::AttackMed2, medium, 0.7, 1.867),
            punch(Command::AttackMed3, medium, 0.7, 1.433),
        ],
        // Acid Stream I, Shock Wave I, Shock Wave II and Drain Stamina Other I
        spells: [(58, 0.06), (64, 0.06), (65, 0.02), (1249, 0.06)]
            .map(|(spell, chance)| KnownSpellRecord {
                spell,
                chance,
                lands: 0.433,
                lasts: 1.033,
            })
            .to_vec(),
        drops: vec![
            DropRecord::trophy(PYREAL_MOTE, 0.005),
            DropRecord::trophy(MUD_GOLEM_HEART, 0.05),
        ],
        treasure: 465,
        mundane: treasure::mundane(465),
        plain: treasure::plain(465),
        magic: treasure::magic(465),
        idles_every: 5.0,
        idles: numbered(vec![gesture(Command::Twitch1, 0.075)]),
        icon: 0x1224,
        setup: 0x0200_07CA,
        motions: 0x0900_0081,
        sounds: 0x2000_0099,
        effects: 0x3400_005E,
        height: 2.085,
        scale: 1.1,
        base_palette: 0x0400_0F46,
        palette: 0x0400_0F46,
        textures: [mud(0, 0x18BA, 0x18B7), mud(0, 0x18BB, 0x18B8)]
            .into_iter()
            .chain(limbs)
            .collect(),
        cell: 0xA0B1_0011,
        x: 56.28,
        y: 2.994,
        z: 66.011,
        qw: 0.7,
        qz: -0.715,
        home_radius: 12.0,
        ..drudge.clone()
    };
    let peck = |command, height, damage, variance, kind: DamageType| AttackRecord {
        damage,
        variance,
        kind: kind.bits(),
        ..fist(command, height, height, 0.633, 1.0)
    };
    let chicken = MonsterRecord {
        id: 0x7EDE_E103,
        class: 24937,
        name: "Chicken".into(),
        kind: 69, // Chicken
        level: 4,
        health: 3,
        stamina: 5,
        mana: 1,
        melee_defense: 25,
        missile_defense: 23,
        magic_defense: 5,
        bludgeon_armor: 0.26,
        bludgeon_resistance: 0.8,
        slash_armor: 0.34,
        slash_resistance: 0.86,
        pierce_armor: 0.18,
        pierce_resistance: 0.8,
        fire_armor: 0.6,
        fire_resistance: 1.0,
        cold_armor: 0.34,
        cold_resistance: 0.86,
        acid_armor: 0.18,
        acid_resistance: 0.8,
        electric_armor: 0.6,
        electric_resistance: 1.0,
        parts: bodies::chicken(),
        melee_attack: 43,
        war_magic: 0,
        strength: 5,
        coordination: 5,
        quickness: 10,
        run: 30,
        walk_speed: 1.235,
        run_speed: 2.47,
        turn_speed: 2.0,
        radius: 0.285,
        awareness: 10.0,
        stops_at: 0.6,
        peaceful: 1,
        experience: 800,
        falls_for: 1.0,
        attacks: vec![
            peck(Command::AttackHigh1, high, 6.0, 0.75, DamageType::PIERCING),
            peck(Command::AttackMed1, medium, 3.0, 0.3, DamageType::SLASHING),
            peck(Command::AttackLow1, low, 3.0, 0.3, DamageType::SLASHING),
        ],
        spells: Vec::new(),
        drops: vec![DropRecord::trophy(CHICKEN, 0.75)],
        treasure: 0,
        mundane: TreasureRecord::default(),
        plain: TreasureRecord::default(),
        magic: TreasureRecord::default(),
        idles_every: 5.0,
        idles: numbered(wandering(gesture)),
        holds: Vec::new(),
        quests: Vec::new(),
        textures: Vec::new(),
        models: Vec::new(),
        icon: 0x2C41,
        setup: 0x0200_05A2,
        motions: 0x0900_012C,
        sounds: 0x2000_009F,
        effects: 0x3400_00A5,
        height: 0.3456,
        scale: 1.0,
        base_palette: 0x0400_15CF,
        palette: 0x0400_15D0,
        translucency: 0.0,
        cell: 0xA9B2_001D,
        x: 91.848,
        y: 118.523,
        z: 93.992,
        qw: 0.115,
        qz: -0.993,
        respawn: 240,
        home_radius: 5.0,
        floor: 0,
        tiles: Vec::new(),
    };
    let shadow_child = MonsterRecord {
        id: 0x7EDE_E104,
        class: 6535,
        name: "Small Shadow Child".into(),
        kind: 22, // Shadow
        level: 8,
        health: 40,
        stamina: 70,
        mana: 50,
        melee_defense: 104,
        missile_defense: 114,
        magic_defense: 57,
        bludgeon_armor: 0.74,
        bludgeon_resistance: 0.67,
        slash_armor: 1.0,
        slash_resistance: 1.0,
        pierce_armor: 0.61,
        pierce_resistance: 0.5,
        fire_armor: 1.0,
        fire_resistance: 1.0,
        cold_armor: 0.3,
        cold_resistance: 0.1,
        acid_armor: 0.38,
        acid_resistance: 0.2,
        electric_armor: 0.61,
        electric_resistance: 0.5,
        parts: bodies::upright([80; 9]),
        melee_attack: 120,
        war_magic: 54,
        strength: 80, // Coordination
        coordination: 80,
        quickness: 100,
        run: 100,
        walk_speed: 1.1538,
        run_speed: 4.0,
        turn_speed: 1.5,
        radius: 0.6788,
        awareness: 17.0,
        stops_at: 0.0,
        falls_for: 1.1,
        attacks: Vec::new(),
        // Flame Bolt I, Frost Bolt I, Lightning Bolt I, Force Bolt I and Whirling Blade I
        spells: [27, 28, 75, 86, 92]
            .map(|spell| KnownSpellRecord {
                spell,
                chance: 0.03,
                lands: 1.92,
                lasts: 4.36,
            })
            .to_vec(),
        drops: vec![DropRecord::trophy(DARK_SPECK, 7.0 / 45.0)],
        treasure: 453,
        mundane: treasure::mundane(453),
        plain: treasure::plain(453),
        magic: treasure::magic(453),
        idles: Vec::new(),
        holds: [YUMI, TRAINING_ARROW]
            .map(|item| HoldRecord { item })
            .to_vec(),
        icon: 0x1BBD,
        setup: 0x0200_0001,
        motions: 0x0900_0001,
        sounds: 0x2000_00B2,
        effects: 0x3400_0063,
        height: 1.835,
        scale: 0.5,
        base_palette: 0x0400_007E,
        palette: 0x0400_0F9C,
        translucency: 0.5,
        cell: 0xABB9_0027,
        x: 99.4446,
        y: 164.2609,
        z: 94.0025,
        qw: 0.99215,
        qz: -0.12507,
        respawn: 1200,
        home_radius: 30.0,
        ..drudge.clone()
    };
    let road_chicken = MonsterRecord {
        id: 0x7EDE_E105,
        class: 25578,
        name: "The Chicken".into(),
        melee_attack: 28,
        experience: 30,
        drops: Vec::new(),
        idles_every: 10.0,
        idles: numbered(vec![
            gesture(Command::Twitch1, 2.0 / 3.0),
            // In the captures, the point was about 18 m from where it stood. It stops 2.6 m
            // before that, on the other side of the road.
            IdleRecord {
                kind: EmoteType::MoveEmoteType as u32,
                chance: 1.0 / 3.0,
                y: 17.97,
                ..IdleRecord::default()
            },
        ]),
        cell: 0xA9B3_0006,
        x: 18.08,
        y: 125.22,
        z: 93.992,
        qw: FRAC_1_SQRT_2,
        qz: -FRAC_1_SQRT_2,
        respawn: 180,
        home_radius: 16.0,
        ..chicken.clone()
    };
    [drudge, rat, golem, chicken, shadow_child, road_chicken]
}

/// All monsters that come with the server, in the order of their IDs.
pub fn all() -> Vec<MonsterRecord> {
    let mut monsters = temporary().to_vec();
    let [_, _, golem, ..] = temporary();
    monsters.extend(cave_of_alabree::monsters());
    monsters.extend(mukkirs::monsters());
    monsters.push(sludge_lord::monster(golem));
    monsters.extend(hollow_minions::monsters());
    monsters
}

fn numbered(mut idles: Vec<IdleRecord>) -> Vec<IdleRecord> {
    for (number, idle) in (0..).zip(&mut idles) {
        idle.number = number;
    }
    idles
}

/// What a chicken does while it's calm: gestures, turns to ten sides, and walks to points
/// around its home.
fn wandering(gesture: impl Fn(Command, f32) -> IdleRecord) -> Vec<IdleRecord> {
    let gestures = [Command::Twitch1, Command::Twitch2].map(|command| gesture(command, 0.25));
    let turns = (0..10u8).map(|side| IdleRecord {
        kind: EmoteType::TurnEmoteType as u32,
        chance: 0.01,
        heading: f32::from(side) * 36.0,
        ..IdleRecord::default()
    });
    // How far to the left and right there are points in each row, from the front one
    let rows = [(3, 1), (2, 2), (1, 3), (0, 3), (-1, 3), (-2, 2), (-3, 1i8)];
    let points = rows
        .into_iter()
        .flat_map(|(y, wide)| (-wide..=wide).map(move |x| [x, y].map(f32::from)));
    let moves = points.map(|[x, y]| IdleRecord {
        kind: EmoteType::MoveEmoteType as u32,
        chance: 0.008,
        x,
        y,
        ..IdleRecord::default()
    });
    gestures.into_iter().chain(turns).chain(moves).collect()
}

impl Monster {
    /// What it has against this kind of damage.
    pub(crate) fn protection(&self, kind: DamageType) -> Protection {
        match kind {
            DamageType::SLASHING => self.slash,
            DamageType::PIERCING => self.pierce,
            DamageType::FIRE => self.fire,
            DamageType::COLD => self.cold,
            DamageType::ACID => self.acid,
            DamageType::ELECTRIC => self.electric,
            // TODO: In ACE World, some monsters elsewhere have something against it.
            NETHER => Protection {
                armor: 1.0,
                resistance: 1.0,
            },
            _ => self.bludgeon,
        }
    }

    /// The armor of the part that a hit from there lands on. `roll` is from 0 to 1, without 1.
    /// In ACE, a hit misses if there's no such part, but all monsters here have one.
    pub(crate) fn armor(
        &self,
        kind: DamageType,
        height: &AttackHeight,
        is_in_front: bool,
        roll: f64,
    ) -> f32 {
        let chance = |part: &PartRecord| part.chance(height, is_in_front);
        let mut left = roll * self.parts.iter().map(chance).sum::<f64>();
        let mut parts = self.parts.iter().filter(|part| chance(part) > 0.0);
        let hit = parts.find(|part| {
            left -= chance(part);
            left < 0.0
        });
        hit.map_or(0.0, |part| part.armor as f32) * self.protection(kind).armor
    }

    /// Find out what the items weigh that can be in its corpse. Unknown ones weigh nothing,
    /// and nobody will see them.
    pub(crate) fn weigh_drops(
        &mut self,
        definitions: &HashMap<u32, Arc<Definition>>,
        details: &AllDetails,
    ) {
        for drop in &mut self.drops {
            let definition = definitions.get(&drop.item);
            drop.burden = definition.map_or(0, |it| Own::burden_of(drop.own.as_ref(), it));
        }
        for treasure in self.treasure.iter_mut().flatten() {
            treasure.weigh(definitions, details);
        }
    }

    /// What's in its corpse, by chance, and what all of that weighs. `roll` gives numbers
    /// from 0 to 1, without 1.
    pub(crate) fn leaves(&self, mut roll: impl FnMut() -> f64) -> (Vec<NewItem>, u32) {
        let (mut left, mut burden) = (Vec::new(), 0u32);
        for drop in &self.drops {
            if roll() < f64::from(drop.chance) {
                let item = drop.item(roll());
                burden = burden.saturating_add(drop.burden.saturating_mul(item.amount.into()));
                left.push(item);
            }
        }
        let treasure = self.treasure.iter().flatten();
        let treasure = treasure.flat_map(|it| it.roll(&mut roll));
        for (item, weight) in treasure {
            burden = burden.saturating_add(weight);
            left.push(item);
        }
        (left, burden)
    }

    /// Whether it ever does anything while it's calm.
    pub(crate) fn can_idle(&self) -> bool {
        !self.idles.is_empty()
    }

    /// What it does while it's calm, if anything. `roll` is from 0 to 1, without 1.
    pub(crate) fn idle(&self, roll: f64) -> Option<&Idle> {
        let mut left = roll as f32;
        let chosen = self.idles.iter().find(|(chance, _)| {
            left -= chance;
            left < 0.0
        });
        chosen.map(|(_, idle)| idle)
    }
}

/// What damage or armor is multiplied by.
const FACTOR: Column = Column::Real(0, MAX_RESISTANCE as i32);

/// The columns of `monster_definitions`, apart from `temporary`.
const DEFINITIONS: [(&str, Column); 51] = [
    ("class", CLASS),
    ("name", Column::Name),
    ("kind", ANY),
    ("level", ANY),
    ("health", Column::Number(1, MAX_HEALTH)),
    ("stamina", ANY),
    ("mana", ANY),
    ("melee_defense", ANY),
    ("missile_defense", ANY),
    ("magic_defense", ANY),
    ("bludgeon_armor", FACTOR),
    ("bludgeon_resistance", FACTOR),
    ("slash_armor", FACTOR),
    ("slash_resistance", FACTOR),
    ("pierce_armor", FACTOR),
    ("pierce_resistance", FACTOR),
    ("fire_armor", FACTOR),
    ("fire_resistance", FACTOR),
    ("cold_armor", FACTOR),
    ("cold_resistance", FACTOR),
    ("acid_armor", FACTOR),
    ("acid_resistance", FACTOR),
    ("electric_armor", FACTOR),
    ("electric_resistance", FACTOR),
    ("melee_attack", ANY),
    ("war_magic", ANY),
    ("strength", ANY),
    ("coordination", ANY),
    ("quickness", ANY),
    ("run", ANY),
    ("walk_speed", Column::Real(0, MAX_ANIMATION_SPEED as i32)),
    ("run_speed", Column::Real(0, MAX_ANIMATION_SPEED as i32)),
    ("turn_speed", Column::Real(0, MAX_TURN_SPEED as i32)),
    ("radius", Column::Real(0, MAX_HEIGHT as i32)),
    ("awareness", Column::Real(0, MAX_HOME_RADIUS as i32)),
    ("stops_at", Column::Real(0, MAX_HOME_RADIUS as i32)),
    ("peaceful", Column::Number(0, 1)),
    ("idles_every", Column::Real(2, MAX_PAUSE as i32)),
    ("experience", ANY),
    ("falls_for", Column::Real(0, MAX_FALL as i32)),
    ("icon", ANY),
    ("setup", ANY),
    ("motions", ANY),
    ("sounds", ANY),
    ("effects", ANY),
    ("height", Column::Real(0, MAX_HEIGHT as i32)),
    ("scale", Column::Real(0, MAX_SCALE as i32)),
    ("base_palette", ANY),
    ("palette", ANY),
    ("translucency", Column::Real(0, 1)),
    ("treasure", ANY),
];

/// The columns of `monster_placements` that those of NPCs don't have.
const OF_MONSTERS: [(&str, Column); 3] = [
    ("respawn", Column::Number(1, u32::MAX)),
    ("home_radius", Column::Real(0, MAX_HOME_RADIUS as i32)),
    ("floor", ANY),
];

/// The columns of `monster_floors`, apart from `temporary`.
const FLOOR_COLUMNS: [(&str, Column); 6] = [
    ("floor", Column::Number(1, u32::MAX)),
    ("cell", ANY),
    ("west", LENGTH),
    ("south", LENGTH),
    ("east", LENGTH),
    ("north", LENGTH),
];

/// The columns of `monster_placements`, apart from `temporary`.
fn placement_columns() -> Vec<(&'static str, Column)> {
    PLACEMENTS.into_iter().chain(OF_MONSTERS).collect()
}

/// The columns of `monster_attacks`, apart from `temporary`.
const ATTACK_COLUMNS: [(&str, Column); 9] = [
    ("class", CLASS),
    ("command", Column::Number(0, 0xFFFF)),
    ("height", Column::Number(1, 3)),
    ("target_height", Column::Number(1, 3)),
    ("lands", Column::Real(0, MAX_SWING as i32)),
    ("lasts", Column::Real(0, MAX_SWING as i32)),
    ("damage", Column::Real(0, MAX_DAMAGE as i32)),
    ("variance", Column::Real(0, 1)),
    ("kind", ANY),
];

/// The columns of `monster_parts`, apart from `temporary`.
const PART_COLUMNS: [(&str, Column); 9] = [
    ("class", CLASS),
    ("part", ANY),
    ("armor", ANY),
    ("high", Column::Real(0, 1)),
    ("medium", Column::Real(0, 1)),
    ("low", Column::Real(0, 1)),
    ("high_behind", Column::Real(0, 1)),
    ("medium_behind", Column::Real(0, 1)),
    ("low_behind", Column::Real(0, 1)),
];

/// The columns of `monster_spells`, apart from `temporary`.
const SPELL_COLUMNS: [(&str, Column); 5] = [
    ("class", CLASS),
    ("spell", Column::Number(0, 0xFFFF)),
    ("chance", Column::Real(0, 1)),
    ("lands", Column::Real(0, MAX_SWING as i32)),
    ("lasts", Column::Real(0, MAX_SWING as i32)),
];

/// The columns of `monster_textures`, apart from `temporary`.
const TEXTURE_COLUMNS: [(&str, Column); 4] = [
    ("class", CLASS),
    ("part", Column::Number(0, 0xFF)),
    ("old", Column::Number(0, 0xFF_FFFF)),
    ("new", Column::Number(0, 0xFF_FFFF)),
];

/// The columns of `monster_models`, apart from `temporary`.
const MODEL_COLUMNS: [(&str, Column); 3] = [
    ("class", CLASS),
    ("part", Column::Number(0, 0xFF)),
    ("model", Column::Number(0, 0xFF_FFFF)),
];

/// The columns of `monster_drops`, apart from `temporary`.
const DROP_COLUMNS: [(&str, Column); 6] = [
    ("class", CLASS),
    ("item", ANY),
    ("least", Column::Number(1, 0xFFFF)),
    ("most", Column::Number(1, 0xFFFF)),
    ("chance", Column::Real(0, 1)),
    ("own_values", Column::Text),
];

/// The columns of `monster_idles`, apart from `temporary`.
const IDLE_COLUMNS: [(&str, Column); 8] = [
    ("class", CLASS),
    ("number", ANY),
    ("kind", ANY),
    ("chance", Column::Real(0, 1)),
    ("command", Column::Number(0, 0xFFFF)),
    ("heading", Column::Real(0, 360)),
    ("x", Column::Real(-MAX_CROSSING as i32, MAX_CROSSING as i32)),
    ("y", Column::Real(-MAX_CROSSING as i32, MAX_CROSSING as i32)),
];
/// The columns of `monster_holds`, apart from `temporary`.
const HOLD_COLUMNS: [(&str, Column); 2] = [("class", CLASS), ("item", CLASS)];
/// The columns of `monster_quests`, apart from `temporary`.
const QUEST_COLUMNS: [(&str, Column); 3] = [
    ("class", CLASS),
    ("quest", Column::Name),
    ("silent", Column::Number(0, 1)),
];

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let placed = all();
    let pets = pets();
    // Several can be of the same class, and on the same floor.
    let mut classes = BTreeSet::new();
    let monsters = placed.iter().chain(&pets);
    let monsters = monsters.filter(|it| classes.insert(it.class));
    let monsters: Vec<&MonsterRecord> = monsters.collect();
    let mut numbers = BTreeSet::new();
    let floors = placed.iter().filter(|it| numbers.insert(it.floor));
    let floors = floors.flat_map(|monster| {
        monster.tiles.iter().map(|tile| {
            let sides = [tile.west, tile.south, tile.east, tile.north];
            let sides = sides.map(|side| format!("{side:?}")).join(", ");
            format!("{}, {}, {sides}", monster.floor, tile.cell)
        })
    });
    let floors = table(
        &table_name(prefix, "monster_floors"),
        &FLOOR_COLUMNS,
        2,
        &floors.collect::<Vec<_>>(),
    );
    let definitions = monsters.iter().map(|monster| {
        let name = monster.name.replace('\'', "''");
        let looks = [
            monster.icon,
            monster.setup,
            monster.motions,
            monster.sounds,
            monster.effects,
        ];
        let moves = [
            monster.walk_speed,
            monster.run_speed,
            monster.turn_speed,
            monster.radius,
            monster.awareness,
            monster.stops_at,
        ];
        let protection = [
            monster.bludgeon_armor,
            monster.bludgeon_resistance,
            monster.slash_armor,
            monster.slash_resistance,
            monster.pierce_armor,
            monster.pierce_resistance,
            monster.fire_armor,
            monster.fire_resistance,
            monster.cold_armor,
            monster.cold_resistance,
            monster.acid_armor,
            monster.acid_resistance,
            monster.electric_armor,
            monster.electric_resistance,
        ];
        format!(
            "{}, '{name}', {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {:?}, {}, {:?}, {}, {:?}, {:?}, {}, {}, {:?}, {}",
            monster.class,
            monster.kind,
            monster.level,
            monster.health,
            monster.stamina,
            monster.mana,
            monster.melee_defense,
            monster.missile_defense,
            monster.magic_defense,
            protection.map(|number| format!("{number:?}")).join(", "),
            monster.melee_attack,
            monster.war_magic,
            monster.strength,
            monster.coordination,
            monster.quickness,
            monster.run,
            moves.map(|number| format!("{number:?}")).join(", "),
            monster.peaceful,
            monster.idles_every,
            monster.experience,
            monster.falls_for,
            looks.map(|id| id.to_string()).join(", "),
            monster.height,
            monster.scale,
            monster.base_palette,
            monster.palette,
            monster.translucency,
            monster.treasure,
        )
    });
    let placements = placed.iter().map(|monster| {
        let place = [monster.x, monster.y, monster.z, monster.qw, monster.qz];
        let place = place.map(|number| format!("{number:?}")).join(", ");
        format!(
            "{}, {}, {}, {place}, {}, {:?}, {}",
            monster.id,
            monster.class,
            monster.cell,
            monster.respawn,
            monster.home_radius,
            monster.floor
        )
    });
    let attacks = monsters.iter().flat_map(|monster| {
        monster.attacks.iter().map(|attack| {
            let numbers = [attack.lands, attack.lasts, attack.damage, attack.variance];
            let numbers = numbers.map(|number| format!("{number:?}")).join(", ");
            format!(
                "{}, {}, {}, {}, {numbers}, {}",
                monster.class, attack.command, attack.height, attack.target_height, attack.kind
            )
        })
    });
    let spells = monsters.iter().flat_map(|monster| {
        monster.spells.iter().map(|known| {
            let numbers = [known.chance, known.lands, known.lasts];
            let numbers = numbers.map(|number| format!("{number:?}")).join(", ");
            format!("{}, {}, {numbers}", monster.class, known.spell)
        })
    });
    let parts = monsters.iter().flat_map(|monster| {
        monster.parts.iter().map(|part| {
            let chances = part.chances().map(|chance| format!("{chance:?}"));
            let PartRecord { part, armor, .. } = part;
            format!("{}, {part}, {armor}, {}", monster.class, chances.join(", "))
        })
    });
    let parts = table(
        &table_name(prefix, "monster_parts"),
        &PART_COLUMNS,
        2,
        &parts.collect::<Vec<_>>(),
    );
    let textures = monsters.iter().flat_map(|monster| {
        let row = |texture: &TextureRecord| {
            let TextureRecord { part, old, new } = texture;
            format!("{}, {part}, {old}, {new}", monster.class)
        };
        monster.textures.iter().map(row)
    });
    let spells = table(
        &table_name(prefix, "monster_spells"),
        &SPELL_COLUMNS,
        2,
        &spells.collect::<Vec<_>>(),
    );
    let textures = table(
        &table_name(prefix, "monster_textures"),
        &TEXTURE_COLUMNS,
        3,
        &textures.collect::<Vec<_>>(),
    );
    let models = monsters.iter().flat_map(|monster| {
        let row = |it: &ModelRecord| format!("{}, {}, {}", monster.class, it.part, it.model);
        monster.models.iter().map(row)
    });
    let models = table(
        &table_name(prefix, "monster_models"),
        &MODEL_COLUMNS,
        2,
        &models.collect::<Vec<_>>(),
    );
    let drops = monsters.iter().flat_map(|monster| {
        let row = |drop: &DropRecord| {
            let DropRecord {
                item,
                least,
                most,
                chance,
                own_values,
            } = drop;
            let own_values = own_values.replace('\'', "''");
            format!(
                "{}, {item}, {least}, {most}, {chance:?}, '{own_values}'",
                monster.class
            )
        };
        monster.drops.iter().map(row)
    });
    let drops = table(
        &table_name(prefix, "monster_drops"),
        &DROP_COLUMNS,
        2,
        &drops.collect::<Vec<_>>(),
    );
    let idles = monsters.iter().flat_map(|monster| {
        monster.idles.iter().map(|idle| {
            let numbers = [idle.heading, idle.x, idle.y];
            let numbers = numbers.map(|number| format!("{number:?}")).join(", ");
            format!(
                "{}, {}, {}, {:?}, {}, {numbers}",
                monster.class, idle.number, idle.kind, idle.chance, idle.command
            )
        })
    });
    let idles = table(
        &table_name(prefix, "monster_idles"),
        &IDLE_COLUMNS,
        2,
        &idles.collect::<Vec<_>>(),
    );
    let holds = monsters.iter().flat_map(|monster| {
        let row = |held: &HoldRecord| format!("{}, {}", monster.class, held.item);
        monster.holds.iter().map(row)
    });
    let holds = table(
        &table_name(prefix, "monster_holds"),
        &HOLD_COLUMNS,
        2,
        &holds.collect::<Vec<_>>(),
    );
    let quests = monsters.iter().flat_map(|monster| {
        let row = |it: &KillQuestRecord| {
            let quest = it.quest.replace('\'', "''");
            format!("{}, '{quest}', {}", monster.class, it.silent)
        };
        monster.quests.iter().map(row)
    });
    let quests = table(
        &table_name(prefix, "monster_quests"),
        &QUEST_COLUMNS,
        2,
        &quests.collect::<Vec<_>>(),
    );
    let attacks = table(
        &table_name(prefix, "monster_attacks"),
        &ATTACK_COLUMNS,
        3,
        &attacks.collect::<Vec<_>>(),
    );
    let definitions = table(
        &table_name(prefix, "monster_definitions"),
        &DEFINITIONS,
        1,
        &definitions.collect::<Vec<_>>(),
    );
    let placements = table(
        &table_name(prefix, "monster_placements"),
        &placement_columns(),
        1,
        &placements.collect::<Vec<_>>(),
    );
    let treasure = treasure::schema(prefix);
    format!(
        "{definitions} {placements} {attacks} {parts} {spells} {textures} {models} {drops} {idles} {holds} {floors} {quests} {treasure}"
    )
}

/// Selects `monster`: a `MonsterRecord` as JSON. Leaves out placements of a class
/// that has no definition. The pets that essences summon are there too, without a place.
pub fn list(prefix: Option<&str>) -> String {
    let [
        definitions,
        placements,
        attacks,
        parts,
        spells,
        textures,
        models,
        drops,
        idles,
        holds,
        floors,
        quests,
        known_quests,
        items,
    ] = [
        "monster_definitions",
        "monster_placements",
        "monster_attacks",
        "monster_parts",
        "monster_spells",
        "monster_textures",
        "monster_models",
        "monster_drops",
        "monster_idles",
        "monster_holds",
        "monster_floors",
        "monster_quests",
        "quest_definitions",
        "item_definitions",
    ]
    .map(|name| table_name(prefix, name));
    let of_placement = placement_columns();
    let names = of_placement.iter().map(|(name, _)| *name);
    let names = names.collect::<Vec<_>>().join(", ");
    // Only the class isn't 0.
    let of_pet = of_placement.iter().map(|(name, _)| match *name {
        "class" => "pet",
        _ => "0",
    });
    let of_pet = of_pet.collect::<Vec<_>>().join(", ");
    let placements = format!(
        "(SELECT {names} FROM {placements} UNION ALL SELECT DISTINCT {of_pet} FROM {items} WHERE pet IS NOT NULL)"
    );
    let of_placement = of_placement.iter().map(|(name, _)| ("p", *name));
    let of_definition = DEFINITIONS[1..].iter().map(|(name, _)| ("d", *name));
    let fields = of_placement
        .chain(of_definition)
        .map(|(table, name)| format!("'{name}', {table}.{name}"));
    // The rows of another table with the same key, as a JSON array.
    let rows = |table: &str, columns: &[(&str, Column)], key: &str, order: &str| {
        let fields = columns[1..].iter();
        let fields = fields.map(|(name, _)| format!("'{name}', t.{name}"));
        let fields = fields.collect::<Vec<_>>().join(", ");
        format!(
            "json((SELECT json_group_array(json_object({fields})) FROM (SELECT * FROM {table} WHERE {key} ORDER BY {order}) t))"
        )
    };
    let list = |table: &str, columns: &[(&str, Column)], order: &str| {
        rows(table, columns, "class = d.class", order)
    };
    let tiles = rows(&floors, &FLOOR_COLUMNS, "floor = p.floor", "cell");
    let attacks = list(&attacks, &ATTACK_COLUMNS, "command, height");
    let parts = list(&parts, &PART_COLUMNS, "part");
    let spells = list(&spells, &SPELL_COLUMNS, "spell");
    let textures = list(&textures, &TEXTURE_COLUMNS, "part, old");
    let models = list(&models, &MODEL_COLUMNS, "part");
    let drops = list(&drops, &DROP_COLUMNS, "item");
    let idles = list(&idles, &IDLE_COLUMNS, "number");
    let holds = list(&holds, &HOLD_COLUMNS, "item");
    let quests = format!(
        "json((SELECT json_group_array(json_object('quest', t.quest, 'silent', t.silent, 'max_solves', t.max_solves)) FROM (SELECT m.quest, m.silent, COALESCE(q.max_solves, 0) AS max_solves FROM {quests} m LEFT JOIN {known_quests} q ON q.name = m.quest WHERE m.class = d.class ORDER BY m.quest) t))"
    );
    let lists = [
        ("attacks", attacks),
        ("parts", parts),
        ("spells", spells),
        ("textures", textures),
        ("models", models),
        ("drops", drops),
        ("idles", idles),
        ("holds", holds),
        ("tiles", tiles),
        ("quests", quests),
        (
            "mundane",
            treasure::part_of(prefix, "d.treasure", "mundane"),
        ),
        ("plain", treasure::part_of(prefix, "d.treasure", "plain")),
        ("magic", treasure::part_of(prefix, "d.treasure", "magic")),
    ];
    let lists = lists.map(|(name, rows)| format!("'{name}', {rows}"));
    let monster = json_object(&fields.chain(lists).collect::<Vec<_>>());
    format!(
        "SELECT {monster} AS monster FROM {placements} p JOIN {definitions} d ON d.class = p.class ORDER BY p.id, p.class"
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use std::collections::BTreeMap;

    use std::iter::repeat;

    use super::*;
    use crate::items::definitions::{self, LITTLE_GREEN_SEEDS, MORE_GREEN_SEEDS};

    #[test]
    fn players_read_how_many_are_left_as_in_retail() {
        let mukkir = mukkirs::monsters()
            .pop()
            .and_then(MonsterRecord::monster)
            .unwrap();
        let [quest] = &*mukkir.quests else {
            panic!("one quest");
        };
        for (kills, expected) in [
            (
                1,
                "You have killed 1 Small Fledgling Mukkirs! You must kill 15 to complete your task.",
            ),
            (
                15,
                "You have killed 15 Small Fledgling Mukkirs! Your task is complete!",
            ),
        ] {
            assert_eq!(quest.describe(kills).as_deref(), Some(expected));
        }
    }

    #[test]
    fn a_monster_that_counts_for_no_real_quest_is_left_out() {
        let mukkir = mukkirs::monsters().pop().unwrap();
        assert!(mukkir.clone().monster().is_some());
        let mut unknown = mukkir.clone();
        unknown.quests[0].max_solves = 0;
        assert_eq!(unknown.monster(), None);
        let mut busy = mukkir.clone();
        busy.quests = vec![mukkir.quests[0].clone(); MAX_QUESTS + 1];
        assert_eq!(busy.monster(), None);
    }

    /// `Command::SpecialAttack1` isn't one of those for claws and fists.
    #[test]
    fn mukkirs_have_a_breath() {
        assert_eq!(Command::SpecialAttack1 as u32, 0xCD);
        let mukkir = mukkirs::monsters()
            .pop()
            .and_then(MonsterRecord::monster)
            .unwrap();
        let breaths = mukkir
            .attacks
            .iter()
            .filter(|it| it.kind == DamageType::COLD);
        assert_eq!(breaths.count(), 3);
    }

    /// The numbers are those of ACE World.
    #[test]
    fn each_part_of_a_monster_has_its_own_armor() {
        use AttackHeight::{High, Low, Medium};
        let monster = |name: &str| {
            let mut all = all().into_iter();
            let record = all.find(|it| it.name == name).unwrap();
            record.monster().unwrap()
        };
        let armor = |name: &str, kind, height, is_in_front, roll| {
            let armor = monster(name).armor(kind, &height, is_in_front, roll);
            (armor * 100.0).round() / 100.0
        };
        let hunter = |height, roll| {
            let armor = armor("Hunter Shreth", DamageType::BLUDGEONING, height, true, roll);
            assert!(armor > 0.0);
            armor / 0.8
        };
        // Head, chest and upper arms, then all from the chest to the upper legs, then the legs
        // and feet
        assert_eq!(
            [0.32, 0.34, 0.99].map(|roll| hunter(High, roll)),
            [65.0, 75.0, 60.0]
        );
        assert_eq!(
            [0.0, 0.2, 0.5, 0.999].map(|roll| hunter(Medium, roll)),
            [75.0, 70.0, 60.0, 45.0]
        );
        assert_eq!([0.0, 0.5, 0.999].map(|roll| hunter(Low, roll)), [45.0; 3]);

        let kinds = [
            (DamageType::SLASHING, 13.5),
            (DamageType::PIERCING, 22.95),
            (DamageType::BLUDGEONING, 36.0),
            (DamageType::COLD, 27.0),
            (DamageType::FIRE, 23.4),
            (DamageType::ACID, 2.7),
            (DamageType::ELECTRIC, 12.15),
        ];
        for (kind, expected) in kinds {
            assert_eq!(
                armor("Hunter Shreth", kind, Low, true, 0.5),
                expected,
                "{kind:?}"
            );
        }
        // Nobody hits the head of a chicken from behind.
        for (is_in_front, expected) in [(true, 6.8), (false, 3.4)] {
            let armor = armor("Chicken", DamageType::SLASHING, High, is_in_front, 0.0);
            assert_eq!(armor, expected);
        }
    }

    /// See `temporary` and the modules of the others for where these are from.
    #[test]
    fn monsters_come_back_as_in_retail() {
        let times = all().into_iter().map(|it| (it.name, it.respawn));
        let times: BTreeSet<_> = times.collect();
        let expected = [
            ("Drudge Skulker", 300),
            ("Tan Rat", 300),
            ("Mud Golem", 300),
            ("Chicken", 240),
            ("Small Shadow Child", 1200),
            ("The Chicken", 180),
            ("Blood Shreth", 120),
            ("Hunter Shreth", 120),
            ("Small Fledgling Mukkir", 600),
            ("Mud Golem Sludge Lord", 1800),
            ("Hollow Minion", 30),
            ("Hollow Minion", 180),
        ];
        let expected = expected.map(|(name, time)| (name.to_string(), time));
        assert_eq!(times, BTreeSet::from(expected));
    }

    #[test]
    fn hits_can_land_on_every_monster() {
        for record in all() {
            let sum = |behind: usize, height: usize| -> f32 {
                let chances = record.parts.iter().map(|part| part.chances());
                chances.map(|chances| chances[behind * 3 + height]).sum()
            };
            for (behind, height) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)] {
                let sum = sum(behind, height);
                assert!(
                    (sum - 1.0).abs() < 0.01,
                    "{} {behind} {height}: {sum}",
                    record.name
                );
            }
        }
    }

    /// Someone who copies a monster has to look these up for the new one: its coordination, and
    /// its own points in the skill that it hits with, both from ACE World 0.9.296. A third of its
    /// strength and coordination adds to that skill, or half of its coordination with a bow.
    #[test]
    fn every_monster_has_its_own_coordination() {
        let known = BTreeMap::from([
            (7, (90, 5)),
            (200, (20, 5)),
            (4110, (70, 20)),
            (4111, (90, 35)),
            (4131, (20, 15)),
            (6535, (80, 80)), // With its bow
            (14430, (140, 170)),
            (14465, (130, 160)),
            (24937, (5, 40)),
            (25578, (5, 25)),
            (27255, (40, 5)),
            (33804, (105, 117)),
        ]);
        for monster in all() {
            let name = &monster.name;
            let Some((coordination, trained)) = known.get(&monster.class) else {
                panic!("{name} isn't in the list");
            };
            let share = match monster.holds[..] {
                [] => (monster.strength + coordination + 1) / 3,
                _ => coordination / 2,
            };
            let found = (monster.coordination, monster.melee_attack);
            assert_eq!(found, (*coordination, trained + share), "{name}");
        }
    }

    #[test]
    fn the_temporary_monsters_leave_those_alone_who_arrive() {
        for record in all() {
            let monster = record.monster().unwrap();
            let way = Position::HOLTBURG.distance(&monster.position);
            let legs = monster.legs;
            assert!(way > 2.0 * f64::from(legs.awareness + legs.home_radius));
        }
    }

    /// The fastest skulkers in the captures ran 5.5 m/s, and they walked 0.80 to 0.89 m/s.
    /// Rats walked up to 3.2 m/s. The rates are those that retail told clients.
    #[test]
    fn monsters_are_as_fast_as_in_the_captures() {
        let [drudge, rat, golem, chicken, ..] =
            temporary().map(|record| record.monster().unwrap().legs);
        let round = |legs: Legs| {
            let numbers = [legs.run_rate.into(), legs.run_speed, legs.walk_speed];
            numbers.map(|number: f64| (number * 100.0).round() / 100.0)
        };
        assert_eq!(round(drudge), [2.18, 5.43, 0.84]);
        assert_eq!(round(rat), [1.46, 10.65, 3.13]);
        assert_eq!(round(golem), [1.36, 3.83, 1.63]);
        // Its rate is from the captures too.
        assert_eq!(round(chicken), [1.36, 3.36, 1.24]);
    }

    /// Together they can't be longer than other names either.
    #[test]
    fn the_name_of_a_pet_leaves_room_for_that_of_its_owner() {
        let [golem] = pets().try_into().unwrap();
        let named = |length| MonsterRecord {
            name: "a".repeat(length),
            ..golem.clone()
        };
        let whole = |length| format!("{}'s {}", "o".repeat(name::MAX_LENGTH), "a".repeat(length));
        assert_eq!(whole(29).len(), MAX_NAME_LENGTH);
        assert!(named(29).pet().is_some());
        assert_eq!(named(30).pet(), None);
    }

    #[test]
    fn clients_are_not_told_about_monsters_that_would_confuse_them() {
        let [drudge, _, good, _, child, _] = temporary();
        let good = MonsterRecord {
            drops: drudge.drops,
            holds: child.holds,
            ..good
        };
        assert!(good.clone().monster().is_some());
        let changes: [fn(&mut MonsterRecord); 70] = [
            |monster| monster.id = 0x5000_0001, // A player's
            |monster| monster.id = 0x7F00_0000, // For what vendors sell
            |monster| monster.id = 0x8000_0000, // An item's
            |monster| monster.class = MAX_CLASS + 1,
            |monster| monster.name = String::new(),
            |monster| monster.name = "a".repeat(MAX_NAME_LENGTH + 1),
            |monster| monster.name = "日本".into(), // Clients can't show it
            |monster| monster.health = 0,
            |monster| monster.health = MAX_HEALTH + 1,
            |monster| monster.bludgeon_resistance = -1.0,
            |monster| monster.bludgeon_resistance = f32::NAN,
            |monster| monster.slash_resistance = -1.0,
            |monster| monster.electric_resistance = -1.0,
            |monster| monster.falls_for = -1.0,
            |monster| monster.falls_for = f32::NAN,
            |monster| monster.respawn = 0,
            |monster| monster.height = -1.0,
            |monster| monster.height = f32::NAN,
            |monster| monster.scale = 0.0,
            |monster| monster.scale = f32::NAN,
            |monster| monster.scale = MAX_SCALE + 1.0,
            |monster| monster.walk_speed = 0.0,
            |monster| monster.run_speed = f32::NAN,
            |monster| monster.radius = -1.0,
            |monster| monster.awareness = f32::INFINITY,
            |monster| monster.stops_at = -1.0,
            |monster| monster.home_radius = -1.0,
            |monster| monster.home_radius = MAX_HOME_RADIUS + 1.0,
            |monster| monster.cell = 0xA9B3_0100, // There are walls
            |monster| monster.x = 193.0,          // Outside of the landblock
            |monster| monster.attacks[0].command = 0x61, // Not an attack
            |monster| monster.attacks[0].command = 0x1_0062,
            |monster| monster.attacks[0].height = 4,
            |monster| monster.attacks[0].target_height = 0,
            |monster| monster.attacks[0].lands = 1.7, // After it ended
            |monster| monster.attacks[0].lands = f32::NAN,
            |monster| monster.attacks[0].lasts = f32::INFINITY,
            |monster| monster.attacks[0].damage = -1.0,
            |monster| monster.attacks[0].variance = 1.5,
            |monster| monster.attacks[0].kind = 0,
            |monster| monster.attacks[0].kind = 3, // Two kinds at once
            |monster| monster.attacks = vec![monster.attacks[0].clone(); MAX_ATTACKS + 1],
            |monster| monster.spells[0].chance = -0.1,
            |monster| monster.spells[0].chance = f32::NAN,
            |monster| monster.spells[0].lands = 1.1, // After it ended
            |monster| monster.spells[0].lasts = f32::INFINITY,
            |monster| monster.spells = vec![monster.spells[0].clone(); MAX_SPELLS + 1],
            |monster| monster.textures = vec![monster.textures[0].clone(); MAX_TEXTURES + 1],
            |monster| monster.models = vec![ModelRecord { part: 0, model: 1 }; MAX_MODELS + 1],
            |monster| monster.drops[0].least = 0,
            |monster| monster.drops[0].least = monster.drops[0].most + 1,
            |monster| monster.drops[0].most = 0x1_0000, // More than a stack can have
            |monster| monster.drops = vec![monster.drops[0].clone(); MAX_DROPS + 1],
            |monster| monster.drops[0].chance = -0.1,
            |monster| monster.drops[0].chance = 1.1,
            |monster| monster.drops[0].chance = f32::NAN,
            |monster| monster.drops[0].own_values = "armor=many".into(),
            |monster| monster.drops[0].most = 2, // Only single items have their own values
            |monster| monster.turn_speed = 0.0,
            |monster| monster.peaceful = 2,
            |monster| monster.idles[0].kind = 1,
            |monster| monster.idles[0].chance = f32::NAN,
            |monster| monster.idles[0].command = Command::Dead as u32,
            |monster| monster.idles[0].command = 0x1_0051,
            |monster| {
                monster.idles[0].kind = EmoteType::TurnEmoteType as u32;
                monster.idles[0].heading = 360.0;
            },
            |monster| {
                monster.idles[0].kind = EmoteType::MoveEmoteType as u32;
                monster.idles[0].x = MAX_OFFSET + 1.0;
            },
            |monster| {
                monster.idles[0].kind = EmoteType::MoveEmoteType as u32;
                monster.idles[0].x = MAX_CROSSING + 1.0;
            },
            |monster| monster.idles_every = 1.0,
            |monster| monster.idles = vec![monster.idles[0].clone(); MAX_IDLES + 1],
            |monster| monster.holds = vec![monster.holds[0].clone(); MAX_HELD + 1],
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut monster = good.clone();
            change(&mut monster);
            assert_eq!(monster.monster(), None, "change {i}");
        }
    }

    #[test]
    fn a_monster_on_a_floor_is_in_a_dungeon_and_can_walk() {
        let shreth = cave_of_alabree::monsters().pop().unwrap();
        assert!(shreth.clone().monster().is_some());
        let changes: [fn(&mut MonsterRecord); 7] = [
            |monster| monster.tiles.clear(), // There's no such floor
            |monster| monster.tiles[0].east -= 1.0,
            |monster| monster.home_radius = 5.0,
            |monster| monster.walk_speed = 0.0,
            |monster| monster.run_speed = 0.0,
            |monster| monster.turn_speed = 0.0,
            |monster| monster.y += 20.0,
        ];
        for (i, change) in changes.into_iter().enumerate() {
            let mut monster = shreth.clone();
            change(&mut monster);
            assert_eq!(monster.monster(), None, "change {i}");
        }
    }

    /// Clients leave out the space at the end and the monster's radius of 0.285 m when they
    /// decide whether it runs.
    #[test]
    fn a_monster_only_crosses_where_clients_have_it_run() {
        for (y, fits) in [(16.0, false), (17.2, false), (17.3, true), (-17.97, true)] {
            let [.., mut road] = temporary();
            road.idles[1].y = y;
            assert_eq!(road.monster().is_some(), fits, "{y}");
        }
    }

    #[test]
    fn a_calm_monster_does_nothing_some_of_the_time() {
        let [drudge, rat, golem, chicken, ..] = temporary().map(|record| record.monster().unwrap());
        let does = |monster: &Monster| {
            let rolls = (0..10_000).map(|roll| f64::from(roll) / 10_000.0);
            rolls
                .filter_map(|roll| monster.idle(roll).cloned())
                .collect::<Vec<_>>()
        };
        assert!(does(&drudge).len().abs_diff(1000) < 5);
        assert!(does(&rat).len().abs_diff(1750) < 5);
        assert!(does(&golem).len().abs_diff(750) < 5);
        let all = does(&chicken);
        assert!(all.len().abs_diff(8960) < 5, "{}", all.len());
        let moves = all.iter().filter(|it| matches!(it, Idle::Move(_))).count();
        assert!(moves.abs_diff(2960) < 5, "{moves}");
        let twitch = Idle::Gesture(Command::Twitch2);
        assert!(
            all.iter()
                .filter(|it| **it == twitch)
                .count()
                .abs_diff(2500)
                < 5
        );
        assert_eq!(chicken.idles.len(), 2 + 10 + 37);
    }

    /// Retail's chances: those of the captures if there are enough corpses, or else ACE World's.
    #[test]
    fn corpses_have_trophies_as_often_as_in_retail() {
        let monsters = all().into_iter().map(|record| record.monster().unwrap());
        let monsters: Vec<_> = monsters.collect();
        // What's there if each of them rolls this
        let classes = |name: &str, roll: f64| {
            let monster = monsters
                .iter()
                .find(|monster| monster.name == name)
                .unwrap();
            let (left, _) = monster.leaves(|| roll);
            left.iter().map(|item| item.class).collect::<Vec<_>>()
        };
        let always = [CHAINMAIL_GIRTH, WAR_AXE];
        let skulker = |roll| {
            let mut left = classes("Drudge Skulker", roll);
            left.retain(|class| !always.contains(class));
            left
        };
        let rare = [DRUDGE_CHARM, PEPPERMINT_STICK, ACADEMY_STAMP];
        assert_eq!(skulker(0.019), rare);
        assert_eq!(skulker(0.021), [PEPPERMINT_STICK, ACADEMY_STAMP]);
        assert_eq!(skulker(0.031), [PEPPERMINT_STICK]);
        assert_eq!(skulker(0.101), [0; 0]);
        assert_eq!(classes("Drudge Skulker", 0.999), always);

        // Each class, and how likely it is.
        let golem = [(PYREAL_MOTE, 0.005), (MUD_GOLEM_HEART, 0.05)];
        let shreth = [(LITTLE_GREEN_SEEDS, 0.01), (MORE_GREEN_SEEDS, 0.01)];
        let expected: [(&str, &[(u32, f64)]); 9] = [
            ("Tan Rat", &[(TAN_RAT_TAIL, 0.15)]),
            ("Mud Golem", &golem),
            ("Mud Golem Sludge Lord", &golem),
            ("Chicken", &[(CHICKEN, 0.75)]),
            ("The Chicken", &[]),
            ("Small Shadow Child", &[(DARK_SPECK, 7.0 / 45.0)]),
            ("Blood Shreth", &shreth),
            ("Hunter Shreth", &shreth),
            ("Small Fledgling Mukkir", &[]),
        ];
        for (name, drops) in expected {
            for (class, chance) in drops {
                assert!(classes(name, chance - 0.001).contains(class), "{name}");
                assert!(!classes(name, chance + 0.001).contains(class), "{name}");
            }
            assert_eq!(classes(name, 0.0).len(), drops.len(), "{name}");
        }
        // It has a bow, but that isn't for players.
        let child = monsters.iter().find(|it| it.name == "Small Shadow Child");
        assert_eq!(child.unwrap().holds, [YUMI, TRAINING_ARROW]);
    }

    /// Those that ACE World 0.9.296 has, apart from the last three, which are captured.
    #[test]
    fn monsters_have_the_treasure_types_of_retail() {
        let known = BTreeMap::from([
            ("Drudge Skulker", 453),
            ("Tan Rat", 459),
            ("Mud Golem", 465),
            ("Chicken", 0),
            ("The Chicken", 0),
            ("Blood Shreth", 459),
            ("Hunter Shreth", 459),
            // TODO: It has 72 and 86 there.
            ("Hollow Minion", 0),
            ("Mud Golem Sludge Lord", 465),
            ("Small Shadow Child", 453),
            ("Small Fledgling Mukkir", 453),
        ]);
        let monsters = all();
        for monster in &monsters {
            let number = known[&*monster.name];
            assert_eq!(monster.treasure, number, "{}", monster.name);
            assert_eq!(monster.mundane, treasure::mundane(number));
            assert_eq!(monster.plain, treasure::plain(number));
            assert_eq!(monster.magic, treasure::magic(number));
        }
        let names: BTreeSet<_> = monsters.iter().map(|it| &*it.name).collect();
        assert_eq!(names.len(), known.len());
    }

    /// How often a kind is there: 17 or 16 of 200 corpses, or half as often again as 34 or 33 of
    /// 100. That fits the captures, see `treasure`.
    #[test]
    fn corpses_hold_treasure_as_often_as_in_retail() {
        let known = definitions::by_class(definitions::temporary());
        let find = |name: &str| {
            let record = all().into_iter().find(|it| it.name == name).unwrap();
            let mut monster = record.monster().unwrap();
            monster.weigh_drops(&known, &AllDetails::new());
            monster
        };
        // Even steps through all rolls: how many, and then the kind of the first and the second
        let count = |name: &str, class: u32| {
            let monster = find(name);
            let steps = || (0..100).map(|step| (f64::from(step) + 0.5) / 100.0);
            let mut found = 0;
            for (amount, kind) in [0.25, 0.75]
                .iter()
                .flat_map(|it| steps().map(move |k| (*it, k)))
            {
                let trophies = std::iter::repeat_n(0.9999, monster.drops.len());
                let always = monster.drops.iter().filter(|it| it.chance == 1.0).count();
                let trophies = trophies.chain(std::iter::repeat_n(0.0, always));
                let thing = [kind, 0.0, 0.0];
                let rolls = trophies.chain([amount]).chain(thing).chain(thing);
                let mut rolls = rolls.chain(repeat(0.0));
                let (left, _) = monster.leaves(|| rolls.next().unwrap());
                found += left.iter().filter(|it| it.class == class).count();
            }
            found
        };
        // Pyreals, Handy Healing Kits, Plain Lockpicks and Lead Peas
        let kinds = [273, 628, 513, 8329];
        for name in ["Drudge Skulker", "Hunter Shreth", "Small Shadow Child"] {
            assert_eq!(
                kinds.map(|class| count(name, class)),
                [17, 16, 16, 17],
                "{name}"
            );
        }
        for name in ["Mud Golem", "Mud Golem Sludge Lord"] {
            assert_eq!(
                kinds.map(|class| count(name, class)),
                [102, 0, 0, 99],
                "{name}"
            );
        }
        assert_eq!(kinds.map(|class| count("Chicken", class)), [0; 4]);
    }

    #[test]
    fn a_monster_needs_a_treasure_type_that_exists() {
        let [drudge, ..] = temporary();
        let unknown = MonsterRecord {
            mundane: TreasureRecord::default(),
            plain: TreasureRecord::default(),
            magic: TreasureRecord::default(),
            ..drudge.clone()
        };
        assert_eq!(unknown.clone().monster(), None);
        let none = MonsterRecord {
            treasure: 0,
            ..unknown
        };
        assert!(none.monster().is_some());
    }

    /// Otherwise, a corpse would have something that nobody can see or take.
    #[test]
    fn everything_that_monsters_leave_is_known() {
        let known = definitions::by_class(definitions::temporary());
        for drop in all().iter().flat_map(|monster| &monster.drops) {
            let most = known[&drop.item].max_stack.into();
            assert!((1..=most).contains(&drop.most), "{}", drop.item);
        }
    }
}
