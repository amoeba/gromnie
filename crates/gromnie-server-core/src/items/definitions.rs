//! What kinds of items there are. They're in the world database, apart from the
//! items that characters have in the shard database. An item only has the class
//! ID of its definition, so definitions can be replaced without touching what
//! anyone has.
//!
//! The columns are for what retail servers sent about nearly every kind of
//! item, or about many, when somebody carried it. What was different
//! for each item, such as its workmanship, is in `own`.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use asheron_rs::enums::{
    AmmoType, ArmorType, AttributeId, AttunedStatus, BondedStatus, CombatUse, Command, ContractId,
    CoverageMask, CurVitalId, DamageType, EquipMask, HookType, IconHighlight, ItemType,
    ObjectDescriptionFlag, SkillId, Sound, Usable, WeaponType, WieldRequirement,
};
use serde::Deserialize;

use crate::cloaks;

use super::starting::{
    ACIDIC_INFUSION, BLACKMOORS_FAVOR, HEALING_TISSUE, LETTER_FROM_ALUVIA, LETTER_FROM_GHARUN,
    LETTER_FROM_THE_SHO, LETTER_FROM_VIAMONT, LETTER_TO_A_GEARKNIGHT, LETTER_TO_A_SHADOW,
    ROUND_SHIELD, TRAINING_BASTONE, TRAINING_BATTLE_AXE, TRAINING_BROAD_SWORD, TRAINING_BUDIAQ,
    TRAINING_CESTUS, TRAINING_CLUB, TRAINING_DABUS, TRAINING_DAGGER, TRAINING_DIRK,
    TRAINING_HAND_AXE, TRAINING_HANDWRAPS, TRAINING_KEN, TRAINING_KNIFE, TRAINING_KNUCKLES,
    TRAINING_MACE, TRAINING_SHORT_SWORD, TRAINING_SPADONE, TRAINING_SPEAR, TRAINING_STAFF,
    TRAINING_STICK, TRAINING_TRIDENT, TRAINING_TUNGI, VIAMONT_TOAST,
};
use super::store::{quote, table};
use super::{
    BOTH_HANDS, CRYPTIC_NOTE, GAMBLING_TOKEN, GLASS_SPHERULE, LETTER_TO_TENSHIN, MUDSLINGER_TOKEN,
    PATHWARDEN_GAUNTLETS, PATHWARDEN_HELM, PATHWARDEN_KEY, PATHWARDEN_SOLLERETS, PATHWARDEN_TOKEN,
    STORAGE_KEY, TASTY_PUDDING, TRADE_NOTE, WOOD_HEART, grouped,
};
use crate::alterations;
use crate::augmentations::{BURDEN_LIMIT, DEATH_SPELL_LOSS};
use crate::bows::{
    THROWING_DAGGER, TRAINING_ARROW, TRAINING_ATLATL, TRAINING_CROSSBOW, TRAINING_DART,
    TRAINING_QUARREL, TRAINING_SHORTBOW, YUMI, is_thrown,
};
use crate::chests::{PATHWARDEN_LOCK, STORAGE_LOCK};
use crate::combat::{
    Damage, PUNCHES, SLASHES, SLASHES_AND_PIERCES, STRIKES_TWICE, THRUSTS, THRUSTS_AND_SLASHES,
};
use crate::fixtures;
use crate::salvage::{
    FULL_FIRE_OPAL_BAG, FULL_GRANITE_BAG, FULL_STEEL_BAG, PINE_BAG, STEEL_BAG, UST,
};
use crate::skills::{ONE_HANDED, TWO_HANDED};
use crate::spells::LAST_EFFECT;
use crate::stamps;
use crate::store::StoreError;

/// Where trinkets are worn. asheron-rs has no name for it; it's `TrinketOne` in
/// ACE's `EquipMask.cs`.
const TRINKET_SLOT: EquipMask = EquipMask::from_bits_retain(0x400_0000);

/// A part of what some trousers cover. asheron-rs has no name for it; it's `Unknown` in ACE's
/// `CoverageMask.cs`. The captures had it for all breeches and for Viamontian Leggings.
const MORE_COVERAGE: CoverageMask = CoverageMask::from_bits_retain(0x1);

/// A kind of item: a row of `item_definitions`, with a field for each column
/// except `temporary`. The numbers are as the client gets them.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Definition {
    /// Retail's number for it, the weenie class ID.
    pub class: u32,
    pub name: String,
    /// If it isn't the name with an "s".
    pub plural: Option<String>,
    /// `ItemType`
    pub kind: u32,
    /// `ObjectDescriptionFlag`
    pub behavior: u32,
    /// `Usable`
    pub usable: Option<u32>,
    /// From how far away it can be used.
    pub use_radius: Option<f32>,
    /// `ItemType`: what it can be used on.
    pub target_kind: Option<u32>,
    /// Icons don't have the 0x06000000 that such IDs start with.
    pub icon: u32,
    pub icon_overlay: Option<u32>,
    pub icon_underlay: Option<u32>,
    /// `IconHighlight`: the glow around the icon.
    pub icon_effects: Option<u32>,
    pub setup_id: u32,
    pub sounds: Option<u32>,
    pub effects: Option<u32>,
    pub scale: Option<f32>,
    /// Of one.
    pub value: u32,
    /// Of one.
    pub burden: u32,
    /// How many can be one item.
    pub max_stack: u16,
    /// How many items fit in it, if it's a pack.
    pub items_capacity: Option<u8>,
    /// How many pages it can have, if it's a book. What's on them is in `books`.
    pub max_pages: Option<u8>,
    /// `EquipMask`: where it's worn or held, if it can be.
    pub slots: Option<u32>,
    /// What someone needs to wear or hold it: for each of up to four things, the
    /// `WieldRequirement`, the number of the skill or attribute, and how much of it, with
    /// spaces between all of them. See `requirements`.
    pub requirements: Option<String>,
    /// `CoverageMask`: what it covers, if it's clothing.
    pub coverage: Option<u32>,
    /// `CombatUse`
    pub combat_use: Option<u8>,
    /// The file that says how it looks by itself, and when it's worn, by body and color. Its
    /// ID starts with 0x10.
    pub clothing_id: Option<u32>,
    /// Which of the colors in that file it has.
    pub palette_template: Option<u32>,
    /// The palette that those colors replace, if it isn't the usual one for clothes or other
    /// items: see `Clothing::describe`. With the usual one, Spine Glaives of every material had
    /// the same colors in the client. It's `PaletteBase` in ACE.
    pub base_palette: Option<u32>,
    /// Which shade of that color, from 0 to 1.
    pub shade: Option<f32>,
    /// `AttunedStatus`: whether whoever has it can't give it to other players, or
    /// put it down.
    pub attuned: Option<u8>,
    /// `BondedStatus`: whether someone keeps it when they die.
    pub bonded: Option<u8>,
    /// 0 if no vendor buys it, whatever else they buy.
    pub sellable: Option<u8>,
    /// Whether a vendor destroys it instead of selling it again: 1 if so.
    pub destroyed_on_sale: Option<u8>,
    /// What someone did who takes one that the world has: see `placements`.
    pub quest: Option<String>,
    /// How many seconds they have to wait then until they can take the next one. That isn't in
    /// a column, but in `quest_definitions`. `None` if it has no quest, or an unknown one.
    pub quest_wait: Option<u32>,
    /// The number of the contract that using it gives: see `contracts`.
    pub contract: Option<u32>,
    /// What it unlocks, if it's a key: whatever has the same `ChestRecord::lock`.
    pub unlocks: Option<String>,
    /// `CurVitalId`: what whoever eats or drinks it gets back, and how much at most.
    pub vital: Option<u32>,
    pub restores: Option<u32>,
    /// `Sound`: what everyone near hears then, if it isn't that of eating.
    pub use_sound: Option<u32>,
    /// How often it can be used, if that uses it up bit by bit. How often each still
    /// can is in `Stack`.
    pub max_uses: Option<u16>,
    /// Items with the same number can't be used for this many seconds after one of them was,
    /// see `connection::gems`. So far, that only works for gems that cast a spell, and for items
    /// that give a contract.
    pub cooldown_id: Option<u16>,
    pub cooldown: Option<f32>,
    /// 1 if using it doesn't use it up, which players see when they examine it.
    pub unlimited_use: Option<u8>,
    /// `SkillId`: the skill that someone needs to use it, and how much of it.
    pub use_skill: Option<u32>,
    pub use_skill_level: Option<u32>,
    /// What using it does to a skill: see `alterations`. asheron-rs has no names for this.
    pub alteration: Option<u32>,
    /// `SkillId`: that skill.
    pub altered_skill: Option<u32>,
    /// `AttributeId`: from which attribute it moves points, and to which.
    pub lowers_attribute: Option<u32>,
    pub raises_attribute: Option<u32>,
    /// Which augmentation it gives whoever uses it: see `augmentations`. asheron-rs has no names for
    /// this. And how much of their experience it costs.
    pub augmentation: Option<u32>,
    pub augmentation_cost: Option<u32>,
    /// The class of the pet that using it summons, if it's an essence.
    pub pet: Option<u32>,
    /// The class of the portal that using it opens a way to, if it's a gem with a spell that
    /// summons portals: see `portals`.
    pub portal: Option<u32>,
    /// What a healing kit adds to the skill of whoever uses it, and by how much it
    /// multiplies what they heal: see `healing`.
    pub healing_bonus: Option<u32>,
    pub healing_factor: Option<f32>,
    /// What a lockpick adds to the skill of whoever uses it. `None` if it isn't one.
    pub lockpick_bonus: Option<u32>,
    /// The number of the spell that using it teaches, if it's a scroll, or casts, if it's a
    /// gem or a wand: see `spells`, `teaches`, `casts` and `casts_on_others`. A vendor casts that
    /// of a service on whoever buys it.
    pub spell: Option<u16>,
    /// `Command`: the gesture of whoever casts that with a wand.
    pub gesture: Option<u32>,
    /// The numbers of the spells that it casts on whoever wears it or on itself, with
    /// spaces between them, in the order in which players see them.
    pub spells: Option<String>,
    /// How strong those are, which is only shown.
    pub spellcraft: Option<u32>,
    /// How much Arcane Lore someone needs for them.
    pub difficulty: Option<u32>,
    /// `SkillId`: another skill that someone needs for them, and how much of it.
    pub magic_skill: Option<u32>,
    pub magic_skill_level: Option<u32>,
    /// How much mana a new one has for them. What's left is in `Own`. If it's a mana charge,
    /// how much it gives to other items.
    pub max_mana: Option<u32>,
    /// The same, if a new one doesn't have all of that.
    pub mana: Option<u32>,
    /// How much of it they use each second.
    pub mana_rate: Option<f32>,
    /// How much mana a mana stone gets from an item for each point that this has, from 0 to 1000.
    /// Without it, it can't take any.
    pub efficiency: Option<f64>,
    /// How likely a mana stone breaks when it gives its mana to others, from 0 to 1. Without it, it
    /// always does.
    pub break_chance: Option<f64>,
    /// What the client shows when someone examines it.
    pub description: Option<String>,
    /// The same, but only for some. The first says how to use it.
    pub use_text: Option<String>,
    pub short_description: Option<String>,
    /// The most that it does, if it's a weapon. The rest of this is for those too:
    /// see `weapon`.
    pub damage: Option<u32>,
    /// Which part of that depends on chance.
    pub damage_variance: Option<f32>,
    /// `DamageType`
    pub damage_type: Option<u32>,
    /// `SkillId`
    pub weapon_skill: Option<u32>,
    /// The higher, the slower.
    pub weapon_time: Option<u32>,
    /// `WeaponType`, which players see when they examine it.
    pub weapon_type: Option<u32>,
    /// `AttackType`: how it can attack, all of them together.
    pub attack_type: Option<u32>,
    /// How many targets each strike can hit at most, if it's more than one.
    pub cleaving: Option<u32>,
    /// What a bow multiplies the damage of its arrows by.
    pub damage_factor: Option<f32>,
    /// How fast it shoots them, in m/s.
    pub missile_speed: Option<f32>,
    /// `AmmoType`: what it shoots, or what it is if something else shoots it.
    pub ammunition_type: Option<u16>,
    /// By how many percent it raises Melee Defense in the hand of whoever fights with it, before
    /// anyone tinkers with it.
    pub melee_defense: Option<u32>,
    /// How much better a wand makes its holder at Mana Conversion: 0.05 is 5%.
    pub mana_conversion: Option<f32>,
    /// What a wand multiplies the damage of war spells by that do its `damage_type`: 1.02 adds 2%.
    pub spell_damage: Option<f32>,
    /// How well it protects whoever wears it, if it's armor or a shield, and what that's
    /// multiplied by for each kind of damage: see `armor`.
    pub armor: Option<u32>,
    pub armor_slashing: Option<f32>,
    pub armor_piercing: Option<f32>,
    pub armor_bludgeoning: Option<f32>,
    pub armor_cold: Option<f32>,
    pub armor_fire: Option<f32>,
    pub armor_acid: Option<f32>,
    pub armor_lightning: Option<f32>,
    /// `ArmorType`: what it's made of, which hits on it sound like.
    pub armor_type: Option<u32>,
    /// `HookType`: which hooks it can hang on, all of them together. The client checks
    /// that, too.
    pub hooks: Option<u16>,
}

/// In `Definition::behavior`: it takes the place of a pack, but nothing fits in it.
pub(super) const REQUIRES_PACK_SLOT: u32 = ObjectDescriptionFlag::REQUIRES_PACK_SLOT.bits();

/// How someone fights with a weapon.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Weapon {
    pub(crate) damage: Damage,
    pub(crate) kind: DamageType,
    /// `AttackType`: how it can attack, all of them together.
    pub(crate) attacks: u32,
    pub(crate) skill: u32,
    pub(crate) time: u32,
    /// How many targets each strike can hit.
    pub(crate) targets: u32,
}

/// The columns, apart from `temporary`, and what each accepts.
const COLUMNS: [(&str, Column); 95] = [
    ("class", Column::Class),
    ("name", Column::Text),
    ("plural", Column::OptionalText),
    ("kind", Column::Number),
    ("behavior", Column::Number),
    ("usable", Column::OptionalNumber),
    ("use_radius", Column::OptionalLength),
    ("target_kind", Column::OptionalNumber),
    ("icon", Column::Number),
    ("icon_overlay", Column::OptionalNumber),
    ("icon_underlay", Column::OptionalNumber),
    ("icon_effects", Column::OptionalNumber),
    ("setup_id", Column::Number),
    ("sounds", Column::OptionalNumber),
    ("effects", Column::OptionalNumber),
    ("scale", Column::OptionalLength),
    ("value", Column::Number),
    ("burden", Column::Number),
    ("max_stack", Column::Amount),
    ("items_capacity", Column::OptionalCapacity),
    ("max_pages", Column::OptionalCapacity),
    ("slots", Column::OptionalNumber),
    ("requirements", Column::OptionalNumbers),
    ("coverage", Column::OptionalNumber),
    ("combat_use", Column::OptionalCapacity),
    ("clothing_id", Column::OptionalNumber),
    ("palette_template", Column::OptionalNumber),
    ("base_palette", Column::OptionalNumber),
    ("shade", Column::OptionalShade),
    ("attuned", Column::OptionalCapacity),
    ("bonded", Column::OptionalCapacity),
    ("sellable", Column::OptionalCapacity),
    ("destroyed_on_sale", Column::OptionalCapacity),
    ("quest", Column::OptionalText),
    ("contract", Column::OptionalNumber),
    ("unlocks", Column::OptionalText),
    ("vital", Column::OptionalNumber),
    ("restores", Column::OptionalNumber),
    ("use_sound", Column::OptionalNumber),
    ("max_uses", Column::OptionalAmount),
    ("cooldown_id", Column::OptionalShort),
    ("cooldown", Column::OptionalLength),
    ("unlimited_use", Column::OptionalCapacity),
    ("use_skill", Column::OptionalNumber),
    ("use_skill_level", Column::OptionalNumber),
    ("alteration", Column::OptionalNumber),
    ("altered_skill", Column::OptionalNumber),
    ("lowers_attribute", Column::OptionalNumber),
    ("raises_attribute", Column::OptionalNumber),
    ("augmentation", Column::OptionalNumber),
    ("augmentation_cost", Column::OptionalNumber),
    ("pet", Column::OptionalNumber),
    ("portal", Column::OptionalNumber),
    ("healing_bonus", Column::OptionalNumber),
    ("healing_factor", Column::OptionalLength),
    ("lockpick_bonus", Column::OptionalNumber),
    ("spell", Column::OptionalShort),
    ("gesture", Column::OptionalNumber),
    ("spells", Column::OptionalNumbers),
    ("spellcraft", Column::OptionalNumber),
    ("difficulty", Column::OptionalNumber),
    ("magic_skill", Column::OptionalNumber),
    ("magic_skill_level", Column::OptionalNumber),
    ("max_mana", Column::OptionalNumber),
    ("mana", Column::OptionalNumber),
    ("mana_rate", Column::OptionalLength),
    ("efficiency", Column::OptionalLength),
    ("break_chance", Column::OptionalShade),
    ("description", Column::OptionalText),
    ("use_text", Column::OptionalText),
    ("short_description", Column::OptionalText),
    ("damage", Column::OptionalNumber),
    ("damage_variance", Column::OptionalShade),
    ("damage_type", Column::OptionalNumber),
    ("weapon_skill", Column::OptionalNumber),
    ("weapon_time", Column::OptionalNumber),
    ("weapon_type", Column::OptionalNumber),
    ("attack_type", Column::OptionalNumber),
    ("cleaving", Column::OptionalNumber),
    ("damage_factor", Column::OptionalLength),
    ("missile_speed", Column::OptionalLength),
    ("ammunition_type", Column::OptionalShort),
    ("melee_defense", Column::OptionalNumber),
    ("mana_conversion", Column::OptionalLength),
    ("spell_damage", Column::OptionalLength),
    ("armor", Column::OptionalNumber),
    ("armor_slashing", Column::OptionalLength),
    ("armor_piercing", Column::OptionalLength),
    ("armor_bludgeoning", Column::OptionalLength),
    ("armor_cold", Column::OptionalLength),
    ("armor_fire", Column::OptionalLength),
    ("armor_acid", Column::OptionalLength),
    ("armor_lightning", Column::OptionalLength),
    ("armor_type", Column::OptionalNumber),
    ("hooks", Column::OptionalShort),
];

#[derive(Clone, Copy)]
enum Column {
    Class,
    Text,
    OptionalText,
    /// Several, with spaces between them
    OptionalNumbers,
    Number,
    OptionalNumber,
    OptionalLength,
    OptionalShade,
    Amount,
    OptionalAmount,
    OptionalCapacity,
    OptionalShort,
}

impl Column {
    /// The checks keep out what `Definition` couldn't have.
    fn sql(self, name: &str) -> String {
        let number =
            |max: u32| format!("typeof({name}) = 'integer' AND {name} BETWEEN 0 AND {max}");
        let real = |max: u32| {
            format!(
                "{name} REAL CHECK ({name} IS NULL OR typeof({name}) = 'real' AND {name} BETWEEN 0 AND {max})"
            )
        };
        let any = number(u32::MAX);
        let text = format!("typeof({name}) = 'text' AND {name} <> ''");
        match self {
            Self::Class => format!("{name} INTEGER PRIMARY KEY CHECK ({any})"),
            Self::Text => format!("{name} TEXT NOT NULL CHECK ({text})"),
            Self::OptionalText => format!("{name} TEXT CHECK ({name} IS NULL OR {text})"),
            Self::OptionalNumbers => format!(
                "{name} TEXT CHECK ({name} IS NULL OR {text} AND {name} NOT GLOB '*[^0-9 ]*')"
            ),
            Self::Number => format!("{name} INTEGER NOT NULL CHECK ({any})"),
            Self::OptionalNumber => format!("{name} INTEGER CHECK ({name} IS NULL OR {any})"),
            Self::OptionalLength => real(1000),
            Self::OptionalShade => real(1),
            Self::Amount => format!(
                "{name} INTEGER NOT NULL CHECK ({} AND {name} > 0)",
                number(u16::MAX.into())
            ),
            Self::OptionalAmount => format!(
                "{name} INTEGER CHECK ({name} IS NULL OR {} AND {name} > 0)",
                number(u16::MAX.into())
            ),
            Self::OptionalCapacity => format!(
                "{name} INTEGER CHECK ({name} IS NULL OR {})",
                number(u8::MAX.into())
            ),
            Self::OptionalShort => format!(
                "{name} INTEGER CHECK ({name} IS NULL OR {})",
                number(u16::MAX.into())
            ),
        }
    }
}

fn column_names(prefix: &str) -> String {
    COLUMNS
        .map(|(name, _)| format!("{prefix}{name}"))
        .join(", ")
}

impl Definition {
    /// Whether it stays with whoever has it. Only NPCs can still get it.
    pub(crate) fn is_attuned(&self) -> bool {
        self.attuned.is_some_and(|status| status > 0)
    }

    /// Whether spells for armor work on it: it's armor, a shield or clothes. In the captures, they
    /// worked on shirts too. Cloaks resist them all, see `cloaks::RESISTS_ALL`.
    pub(crate) fn is_vestment(&self) -> bool {
        self.kind & (ItemType::ARMOR | ItemType::CLOTHING).bits() != 0 && !self.is_cloak()
    }

    /// Whether spells for weapons work on it. As in ACE, they don't work on arrows
    /// (`VerifyNonComponentTargetType` in `Player_Magic.cs`). TODO: Things to throw, as stacks
    /// can't have spells here.
    pub(crate) fn is_weapon(&self) -> bool {
        self.kind & (ItemType::MELEE_WEAPON | ItemType::MISSILE_WEAPON).bits() != 0
            && self.slots != Some(EquipMask::AMMUNITION.bits())
            && self.max_stack == 1
    }

    /// Whether it's something that a vendor does: whoever buys it gets no item, but the vendor
    /// casts its `spell` on them.
    pub(crate) fn is_service(&self) -> bool {
        self.kind == ItemType::SERVICE.bits()
    }

    /// Whether it's a trade note, which has the same price at every vendor.
    pub(crate) fn is_note(&self) -> bool {
        self.kind == ItemType::PROMISSORY_NOTE.bits()
    }

    /// Whether it takes the place of a pack in the main one. That's so for packs, and for
    /// what casters focus with. Then it doesn't fit in others.
    pub(crate) fn takes_pack_slot(&self) -> bool {
        self.items_capacity.is_some() || self.behavior & REQUIRES_PACK_SLOT != 0
    }

    /// The number of the spell that using it teaches, if it's a scroll.
    pub(crate) fn teaches(&self) -> Option<u16> {
        let casts = [ItemType::GEM, ItemType::CASTER].map(|kind| kind.bits());
        let is_scroll = !casts.contains(&self.kind) && self.kind & ItemType::SERVICE.bits() == 0;
        self.spell.filter(|_| is_scroll)
    }

    /// The number of the spell that using it casts, if it's a gem.
    pub(crate) fn casts(&self) -> Option<u16> {
        self.spell.filter(|_| self.kind == ItemType::GEM.bits())
    }

    /// The number of the spell that whoever holds it can cast on something with it, if it's a
    /// wand.
    pub(crate) fn casts_on_others(&self) -> Option<u16> {
        self.spell.filter(|_| self.kind == ItemType::CASTER.bits())
    }

    /// The number of the cooldown that using it starts, and how many seconds that takes.
    pub(crate) fn cooldown(&self) -> Option<(u16, u32)> {
        let seconds = self.cooldown?.round() as u32;
        self.cooldown_id.zip(Some(seconds).filter(|it| *it > 0))
    }

    /// The skill that someone needs to use it, and how much of it.
    pub(crate) fn use_skill(&self) -> Option<(u32, u32)> {
        self.use_skill.zip(self.use_skill_level)
    }

    /// The numbers of its spells, see `spells`.
    pub(crate) fn spells(&self) -> Vec<u16> {
        let numbers = self.spells.iter().flat_map(|it| it.split_whitespace());
        numbers.filter_map(|it| it.parse().ok()).collect()
    }

    /// How to fight with it. `None` if it isn't a weapon that anyone can use yet.
    ///
    /// TODO: Weapons for two hands that thrust, such as spears. Weapons that can strike more than
    /// twice at a time, or both once and several times, and weapons for the fists that slash and
    /// pierce.
    pub(crate) fn weapon(&self) -> Option<Weapon> {
        let kinds = [
            DamageType::SLASHING,
            DamageType::PIERCING,
            DamageType::BLUDGEONING,
        ];
        let weapon = self.any_weapon()?;
        let does_one = kinds.contains(&weapon.kind);
        let slots = EquipMask::from_bits_retain(self.slots?);
        let can_use = match slots {
            EquipMask::MELEE_WEAPON => {
                ONE_HANDED.contains(&weapon.skill)
                    && match weapon.attacks {
                        PUNCHES | THRUSTS | SLASHES => does_one,
                        THRUSTS_AND_SLASHES | STRIKES_TWICE => {
                            does_one || weapon.kind == SLASHES_AND_PIERCES
                        }
                        _ => false,
                    }
            }
            BOTH_HANDS => weapon.attacks == SLASHES && weapon.skill == TWO_HANDED && does_one,
            _ => false,
        };
        can_use.then_some(weapon)
    }

    /// What it does as a weapon, also if nobody can fight with it yet.
    pub(crate) fn any_weapon(&self) -> Option<Weapon> {
        Some(Weapon {
            damage: Damage {
                most: self.damage? as f32,
                variance: self.damage_variance?,
            },
            kind: DamageType::from_bits(self.damage_type?)?,
            attacks: self.attack_type.unwrap_or_default(),
            skill: self.weapon_skill?,
            time: self.weapon_time?,
            targets: self.cleaving.unwrap_or(1),
        })
    }

    /// What it does when it's shot, and the kind of damage. `None` for anything but
    /// ammunition and things to throw.
    pub(crate) fn missile_damage(&self) -> Option<(Damage, DamageType)> {
        let damage = Damage {
            most: self.damage? as f32,
            variance: self.damage_variance?,
        };
        let kind = DamageType::from_bits(self.damage_type?)?;
        let is_ammunition = self.slots == Some(EquipMask::AMMUNITION.bits());
        (is_ammunition || is_thrown(self)).then_some((damage, kind))
    }

    /// What more than one are called. Without a plural of their own, retail's server
    /// only added an s, also to "The Story of the Lost Sisters". ACE adds "es" there.
    pub(crate) fn plural(&self) -> String {
        let plural = self.plural.clone();
        plural.unwrap_or_else(|| format!("{}s", self.name))
    }

    /// As SQL, in the order of `COLUMNS`.
    fn values(&self) -> String {
        let number = |number: Option<u32>| number.map_or("NULL".into(), |n| n.to_string());
        let length = |length: Option<f32>| length.map_or("NULL".into(), |l| format!("{l:?}"));
        let exact = |number: Option<f64>| number.map_or("NULL".into(), |n| format!("{n:?}"));
        let values: [String; COLUMNS.len()] = [
            self.class.to_string(),
            quote(&self.name),
            self.plural.as_deref().map_or("NULL".into(), quote),
            self.kind.to_string(),
            self.behavior.to_string(),
            number(self.usable),
            length(self.use_radius),
            number(self.target_kind),
            self.icon.to_string(),
            number(self.icon_overlay),
            number(self.icon_underlay),
            number(self.icon_effects),
            self.setup_id.to_string(),
            number(self.sounds),
            number(self.effects),
            length(self.scale),
            self.value.to_string(),
            self.burden.to_string(),
            self.max_stack.to_string(),
            number(self.items_capacity.map(Into::into)),
            number(self.max_pages.map(Into::into)),
            number(self.slots),
            self.requirements.as_deref().map_or("NULL".into(), quote),
            number(self.coverage),
            number(self.combat_use.map(Into::into)),
            number(self.clothing_id),
            number(self.palette_template),
            number(self.base_palette),
            length(self.shade),
            number(self.attuned.map(Into::into)),
            number(self.bonded.map(Into::into)),
            number(self.sellable.map(Into::into)),
            number(self.destroyed_on_sale.map(Into::into)),
            self.quest.as_deref().map_or("NULL".into(), quote),
            number(self.contract),
            self.unlocks.as_deref().map_or("NULL".into(), quote),
            number(self.vital),
            number(self.restores),
            number(self.use_sound),
            number(self.max_uses.map(Into::into)),
            number(self.cooldown_id.map(Into::into)),
            length(self.cooldown),
            number(self.unlimited_use.map(Into::into)),
            number(self.use_skill),
            number(self.use_skill_level),
            number(self.alteration),
            number(self.altered_skill),
            number(self.lowers_attribute),
            number(self.raises_attribute),
            number(self.augmentation),
            number(self.augmentation_cost),
            number(self.pet),
            number(self.portal),
            number(self.healing_bonus),
            length(self.healing_factor),
            number(self.lockpick_bonus),
            number(self.spell.map(Into::into)),
            number(self.gesture),
            self.spells.as_deref().map_or("NULL".into(), quote),
            number(self.spellcraft),
            number(self.difficulty),
            number(self.magic_skill),
            number(self.magic_skill_level),
            number(self.max_mana),
            number(self.mana),
            length(self.mana_rate),
            exact(self.efficiency),
            exact(self.break_chance),
            self.description.as_deref().map_or("NULL".into(), quote),
            self.use_text.as_deref().map_or("NULL".into(), quote),
            self.short_description
                .as_deref()
                .map_or("NULL".into(), quote),
            number(self.damage),
            length(self.damage_variance),
            number(self.damage_type),
            number(self.weapon_skill),
            number(self.weapon_time),
            number(self.weapon_type),
            number(self.attack_type),
            number(self.cleaving),
            length(self.damage_factor),
            length(self.missile_speed),
            number(self.ammunition_type.map(Into::into)),
            number(self.melee_defense),
            length(self.mana_conversion),
            length(self.spell_damage),
            number(self.armor),
            length(self.armor_slashing),
            length(self.armor_piercing),
            length(self.armor_bludgeoning),
            length(self.armor_cold),
            length(self.armor_fire),
            length(self.armor_acid),
            length(self.armor_lightning),
            number(self.armor_type),
            number(self.hooks.map(Into::into)),
        ];
        values.join(", ")
    }
}

/// What's random treasure of tier 1, see `treasure`.
pub(crate) const STUDDED_LEATHER_GIRTH: u32 = 63;
pub(crate) const CHAINMAIL_LEGGINGS: u32 = 80;
pub(crate) const CLOTH_GLOVES: u32 = 121;
pub(crate) const SHOES: u32 = 132;
pub(crate) const CHAINMAIL_BREASTPLATE: u32 = 414;
pub(crate) const DOUBLET: u32 = 2596;
pub(crate) const STEEL_TOED_BOOTS: u32 = 7897;
pub(crate) const CHAINMAIL_GIRTH: u32 = 415;
pub(crate) const WAR_AXE: u32 = 31769;
pub(crate) const LIGHT_CROSSBOW: u32 = 312;
pub(crate) const STAFF: u32 = 2547;
pub(crate) const SPINE_GLAIVE: u32 = 31779;
/// What gives armor another color, see `dyes`, and what's left of it.
pub(crate) const LAPYAN_DYE_POT: u32 = 8650;
pub(crate) const HENNACIN_DYE_POT: u32 = 8044;
/// What takes the look off armor, and what that makes of a girth: see `tailoring`.
pub(crate) const ARMOR_TAILORING_KIT: u32 = 41956;
pub(crate) const GIRTH_APPEARANCE: u32 = 42409;
pub(crate) const COOKING_POT: u32 = 4759;
/// Two gems that make a third one, which moves points from one attribute to the other.
pub(crate) const LOWERING_STRENGTH: u32 = 22942;
pub(crate) const RAISING_COORDINATION: u32 = 22943;
pub(crate) const STRENGTH_TO_COORDINATION: u32 = 23070;
/// What summons a Mud Golem, and the class of that.
pub(crate) const MUD_GOLEM_ESSENCE: u32 = 48886;
pub const MUD_GOLEM_PET: u32 = 48887;
/// Cloaks, see `cloaks`.
pub(crate) const PLAIN_CLOAK: u32 = 44840;
pub(crate) const CHEVRON_CLOAK: u32 = 44850;
/// The trophies that Drudge Skulkers leave, see `monsters`.
pub(crate) const DRUDGE_CHARM: u32 = 3669;
pub(crate) const PEPPERMINT_STICK: u32 = 13222;
pub(crate) const ACADEMY_STAMP: u32 = 20854;
/// What other monsters leave.
pub(crate) const CHICKEN: u32 = 262;
pub(crate) const TAN_RAT_TAIL: u32 = 4133;
pub(crate) const DARK_SPECK: u32 = 6060;
pub(crate) const PYREAL_MOTE: u32 = 6353;
pub(crate) const MUD_GOLEM_HEART: u32 = 11351;
/// Two kinds with the same name, which look the same.
pub(crate) const LITTLE_GREEN_SEEDS: u32 = 11688;
pub(crate) const MORE_GREEN_SEEDS: u32 = 11689;

/// How to use a mana stone that has some mana, in the captures.
pub(super) const GIVES_MANA: &str =
    "Use on a magic item to give the stone's stored Mana to that item.";
/// The same for an empty one.
pub(super) const DRAINS_MANA: &str = "Use on a magic item to destroy that item and drain its Mana.";
/// What both kinds of bags of steel say.
const FOR_ARMOR: &str = "Apply this material to treasure-generated armor to increase the armor's armor level by 20. This material cannot be used on Covenant Armor.";

/// TODO: These are temporary, until there's data for all items. All of it is
/// from what retail servers sent about these in January 2017, apart from the names
/// of the quests.
pub(crate) fn temporary() -> Vec<Definition> {
    let food = |class, name: &str, plural: Option<&str>, icon, setup_id| Definition {
        class,
        name: name.into(),
        plural: plural.map(Into::into),
        kind: ItemType::FOOD.bits(),
        behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::FOOD).bits(),
        usable: Some(Usable::SOURCE_CONTAINED.bits()),
        use_radius: None,
        target_kind: None,
        icon,
        icon_overlay: None,
        icon_underlay: None,
        icon_effects: None,
        setup_id,
        sounds: Some(0x2000_0014),
        effects: Some(0x3400_002B),
        scale: None,
        value: 7,
        burden: 50,
        max_stack: 100,
        items_capacity: None,
        max_pages: None,
        slots: None,
        requirements: None,
        coverage: None,
        combat_use: None,
        clothing_id: None,
        palette_template: None,
        base_palette: None,
        shade: None,
        attuned: None,
        bonded: None,
        sellable: None,
        destroyed_on_sale: None,
        quest: None,
        quest_wait: None,
        contract: None,
        unlocks: None,
        vital: None,
        restores: None,
        use_sound: None,
        max_uses: None,
        cooldown_id: None,
        cooldown: None,
        unlimited_use: None,
        use_skill: None,
        use_skill_level: None,
        alteration: None,
        altered_skill: None,
        lowers_attribute: None,
        raises_attribute: None,
        augmentation: None,
        augmentation_cost: None,
        pet: None,
        portal: None,
        healing_bonus: None,
        healing_factor: None,
        lockpick_bonus: None,
        spell: None,
        gesture: None,
        spells: None,
        spellcraft: None,
        difficulty: None,
        magic_skill: None,
        magic_skill_level: None,
        max_mana: None,
        mana: None,
        mana_rate: None,
        efficiency: None,
        break_chance: None,
        description: None,
        use_text: None,
        short_description: None,
        damage: None,
        damage_variance: None,
        damage_type: None,
        weapon_skill: None,
        weapon_time: None,
        weapon_type: None,
        attack_type: None,
        cleaving: None,
        damage_factor: None,
        missile_speed: None,
        ammunition_type: None,
        melee_defense: None,
        mana_conversion: None,
        spell_damage: None,
        armor: None,
        armor_slashing: None,
        armor_piercing: None,
        armor_bludgeoning: None,
        armor_cold: None,
        armor_fire: None,
        armor_acid: None,
        armor_lightning: None,
        armor_type: None,
        hooks: None,
    };
    let restoring = |vital: CurVitalId, restores, definition| Definition {
        vital: Some(vital as u32),
        restores: Some(restores),
        ..definition
    };
    let drink = |definition| Definition {
        use_sound: Some(Sound::Drink1 as u32),
        ..definition
    };
    let on_walls_and_ground = HookType::WALL | HookType::FLOOR | HookType::YARD;
    // Which file in the client's data has the colors, textures and models of these, and the
    // number of the color there. Together, they give what retail sent: nearly all of each kind
    // looked the same in the captures. Of the few that came in many colors, it's the one that
    // goes with the icon.
    let colored = |clothing_id, palette_template, definition| Definition {
        clothing_id: Some(clothing_id),
        palette_template: Some(palette_template),
        ..definition
    };
    let potion = |class, name: &str, plural: Option<&str>, icon, value, vital, color| {
        let bottle = Definition {
            kind: ItemType::MISC.bits(),
            value,
            burden: 15,
            hooks: Some(on_walls_and_ground.bits()),
            ..food(class, name, plural, icon, 0x0200_00AB)
        };
        drink(restoring(vital, 25, colored(0x1000_0168, color, bottle)))
    };
    let ingredient = |class, name: &str, plural: &str, icon, setup_id| Definition {
        kind: ItemType::CRAFT_COOKING_BASE.bits(),
        behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
        usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_CONTAINED).bits()),
        target_kind: Some((ItemType::FOOD | ItemType::CRAFT_COOKING_BASE).bits()),
        ..food(class, name, Some(plural), icon, setup_id)
    };
    // As in the captures, apart from how many are in a stack, and the description of the Hennacin
    // one, which nobody examined there. Both are ACE World's.
    let dye_pot = |class, name: &str, plural, icon, color, plant| Definition {
        value: 100,
        burden: 150,
        target_kind: Some((ItemType::ARMOR | ItemType::CLOTHING | ItemType::MISC).bits()),
        sellable: Some(0),
        use_text: Some("This item is used in cooking.".into()),
        description: Some(format!(
            "A pot with dye made from the crushed leaves of a {plant} plant. The stench it gives off is overwhelmingly noxious. If applied improperly, the dye could harm the target's color and armor value permanently. "
        )),
        ..colored(
            0x1000_0244,
            color,
            ingredient(class, name, plural, icon, 0x0200_0911),
        )
    };
    // Only what it adds to the skill is from ACE World: examining one didn't show that.
    let lockpick = |class, name: &str, icon, value, uses, bonus| Definition {
        kind: ItemType::KEY.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::LOCKPICK)
            .bits(),
        usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_REMOTE).bits()),
        target_kind: Some((ItemType::MISC | ItemType::CONTAINER).bits()),
        sounds: None,
        effects: None,
        scale: Some(2.0),
        value,
        max_stack: 1,
        max_uses: Some(uses),
        lockpick_bonus: Some(bonus),
        use_text: Some("Use this item on a locked door or chest to pick the lock.".into()),
        ..food(class, name, None, icon, 0x0200_0166)
    };
    let healing_kit = |class, name: &str, icon, value, uses, bonus| Definition {
        kind: ItemType::MISC.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::HEALER)
            .bits(),
        usable: Some(
            (Usable::SOURCE_CONTAINED | Usable::TARGET_SELF | Usable::TARGET_REMOTE).bits(),
        ),
        target_kind: Some(ItemType::CREATURE.bits()),
        sounds: None,
        effects: None,
        value,
        max_stack: 1,
        max_uses: Some(uses),
        healing_bonus: Some(bonus),
        healing_factor: Some(1.0),
        ..food(class, name, None, icon, 0x0200_02FA)
    };
    // An empty one. What players read about a full one is in `Stack::use_text`.
    let mana_stone = |class, name: &str, icon, setup_id, value, efficiency, chance| Definition {
        efficiency: Some(efficiency),
        break_chance: Some(chance),
        kind: ItemType::MANA_STONE.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE).bits(),
        usable: Some(
            (Usable::SOURCE_CONTAINED | Usable::TARGET_SELF | Usable::TARGET_CONTAINED).bits(),
        ),
        target_kind: Some(
            (ItemType::MELEE_WEAPON
                | ItemType::ARMOR
                | ItemType::CLOTHING
                | ItemType::JEWELRY
                | ItemType::CREATURE
                | ItemType::MISSILE_WEAPON
                | ItemType::GEM
                | ItemType::CASTER)
                .bits(),
        ),
        sounds: None,
        effects: None,
        value,
        max_stack: 1,
        hooks: Some(HookType::WALL.bits()),
        use_text: Some(DRAINS_MANA.into()),
        ..food(class, name, None, icon, setup_id)
    };
    // What all bags of salvage have in common
    let salvage = |definition| Definition {
        kind: ItemType::TINKERING_MATERIAL.bits(),
        behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::INSCRIBABLE).bits(),
        usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_CONTAINED).bits()),
        value: 0,
        burden: 100,
        max_stack: 1,
        max_uses: Some(100),
        hooks: Some((HookType::FLOOR | HookType::YARD).bits()),
        bonded: Some(BondedStatus::Bonded as u8),
        ..definition
    };
    // What Pathwardens give. These weren't bonded in retail, but they are in ACE World.
    let full_bag =
        |class, (icon, color), target_kind: ItemType, use_text: &str, text: &str| Definition {
            value: 10,
            bonded: None,
            target_kind: Some(target_kind.bits()),
            use_text: Some(use_text.into()),
            description: Some(text.into()),
            ..salvage(colored(
                0x1000_058A,
                color,
                food(class, "Salvage", None, icon, 0x0200_0181),
            ))
        };
    // Both numbers are what examining them showed. What it's made of is from the sounds of
    // hits on it, or from ACE World for the shield, which has none.
    let protecting = |level, factors: [f32; 7], made_of: ArmorType, definition| {
        let [slashing, piercing, bludgeoning, cold, fire, acid, lightning] = factors.map(Some);
        Definition {
            armor: Some(level),
            armor_slashing: slashing,
            armor_piercing: piercing,
            armor_bludgeoning: bludgeoning,
            armor_cold: cold,
            armor_fire: fire,
            armor_acid: acid,
            armor_lightning: lightning,
            armor_type: Some(made_of as u32),
            ..definition
        }
    };
    // The file is the one that character creation has for this class, in the
    // client's data. Retail's items had many colors and shades: each has one here that
    // goes with its icon, and that somebody's item had. What a new character chose is
    // among the item's own values.
    let clothing = |clothing_id, palette_template, shade, definition| Definition {
        clothing_id: Some(clothing_id),
        palette_template: Some(palette_template),
        shade: Some(shade),
        ..definition
    };
    let wearable =
        |class, name: &str, kind: ItemType, slots: EquipMask, icon, setup_id| Definition {
            kind: kind.bits(),
            behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            usable: Some(Usable::SOURCE_UNUSABLE.bits()),
            max_stack: 1,
            slots: Some(slots.bits()),
            ..food(class, name, None, icon, setup_id)
        };
    // What new characters can choose to wear, besides what's written out below.
    let garment = |name: (u32, &str), kind, slots, coverage: CoverageMask, worth, look, color| {
        let (class, name) = name;
        let (value, burden) = worth;
        let (setup_id, clothing_id) = look;
        let (icon, palette_template, shade) = color;
        let definition = wearable(class, name, kind, slots, icon, setup_id);
        let definition = Definition {
            value,
            burden,
            coverage: Some(coverage.bits()),
            ..definition
        };
        clothing(clothing_id, palette_template, shade, definition)
    };
    // As with the shirt, the captures had no coverage of the abdomen for these.
    let shirt = |class, name, worth, look, color| {
        let sleeves = EquipMask::UPPER_ARMS_UNDERWEAR | EquipMask::LOWER_ARMS_UNDERWEAR;
        let coverage = CoverageMask::CHEST_UNDERWEAR
            | CoverageMask::UPPER_ARMS_UNDERWEAR
            | CoverageMask::LOWER_ARMS_UNDERWEAR;
        let slots = EquipMask::CHEST_UNDERWEAR | EquipMask::ABDOMEN_UNDERWEAR | sleeves;
        let name = (class, name);
        garment(
            name,
            ItemType::CLOTHING,
            slots,
            coverage,
            worth,
            look,
            color,
        )
    };
    let tunic = |class, name, clothing_id, color| {
        let slots = EquipMask::CHEST_UNDERWEAR
            | EquipMask::ABDOMEN_UNDERWEAR
            | EquipMask::UPPER_ARMS_UNDERWEAR;
        let coverage = CoverageMask::CHEST_UNDERWEAR | CoverageMask::UPPER_ARMS_UNDERWEAR;
        let (name, look) = ((class, name), (0x0200_01C3, clothing_id));
        garment(
            name,
            ItemType::CLOTHING,
            slots,
            coverage,
            (12, 57),
            look,
            color,
        )
    };
    let vest = |class, name, clothing_id, color| {
        let slots = EquipMask::CHEST_UNDERWEAR | EquipMask::ABDOMEN_UNDERWEAR;
        let coverage = CoverageMask::CHEST_UNDERWEAR;
        let (name, look) = ((class, name), (0x0200_01A6, clothing_id));
        garment(
            name,
            ItemType::CLOTHING,
            slots,
            coverage,
            (10, 38),
            look,
            color,
        )
    };
    let pants = |class, name, clothing_id, color| {
        let slots = EquipMask::ABDOMEN_UNDERWEAR
            | EquipMask::UPPER_LEGS_UNDERWEAR
            | EquipMask::LOWER_LEGS_UNDERWEAR;
        let coverage = CoverageMask::ABDOMEN_UNDERWEAR
            | CoverageMask::UPPER_LEGS_UNDERWEAR
            | CoverageMask::LOWER_LEGS_UNDERWEAR;
        let (name, look) = ((class, name), (0x0200_00DD, clothing_id));
        garment(
            name,
            ItemType::CLOTHING,
            slots,
            coverage,
            (30, 135),
            look,
            color,
        )
    };
    let short_pants = |class, name, coverage, worth, look, color| {
        let slots = EquipMask::ABDOMEN_UNDERWEAR | EquipMask::UPPER_LEGS_UNDERWEAR;
        let name = (class, name);
        garment(
            name,
            ItemType::CLOTHING,
            slots,
            coverage,
            worth,
            look,
            color,
        )
    };
    let breeches = |class, name, clothing_id, color| {
        let coverage =
            CoverageMask::ABDOMEN_UNDERWEAR | CoverageMask::UPPER_LEGS_UNDERWEAR | MORE_COVERAGE;
        let look = (0x0200_0210, clothing_id);
        short_pants(class, name, coverage, (20, 90), look, color)
    };
    let cloth = |level, definition| {
        protecting(
            level,
            [1.2, 0.8, 1.0, 0.5, 0.5, 0.3, 0.8],
            ArmorType::Cloth,
            definition,
        )
    };
    let hat = |class, name, value, look, color| {
        let (kind, slots) = (ItemType::CLOTHING, EquipMask::HEAD);
        let (name, worth) = ((class, name), (value, 23));
        let hat = garment(name, kind, slots, CoverageMask::HEAD, worth, look, color);
        Definition {
            hooks: Some(HookType::WALL.bits()),
            ..cloth(20, hat)
        }
    };
    let shoes = |name, kind, slots, worth, look, color| {
        garment(name, kind, slots, CoverageMask::FEET, worth, look, color)
    };
    let leather = |level, made_of, definition| {
        protecting(
            level,
            [1.0, 0.8, 1.0, 0.5, 0.5, 0.3, 0.6],
            made_of,
            definition,
        )
    };
    // What the smiths of the training academy made. All of this is from the captures, but not
    // everyone examined every kind: see where they are below.
    let training = |class, kind: &str, icon, setup_id, clothing_id, skill: SkillId, does| {
        let (damage, damage_type, weapon_time, weapon_type): (_, DamageType, _, WeaponType) = does;
        let attacks = match weapon_type {
            WeaponType::Unarmed => PUNCHES,
            WeaponType::Spear => THRUSTS,
            WeaponType::Dagger | WeaponType::Staff | WeaponType::Sword => THRUSTS_AND_SLASHES,
            _ => SLASHES,
        };
        let is_put = match weapon_type {
            WeaponType::Sword => "placed",
            _ => "used",
        };
        let is_for_fists = attacks == PUNCHES;
        let name = format!("Training {kind}");
        let slots = EquipMask::MELEE_WEAPON;
        let weapon = wearable(class, &name, ItemType::MELEE_WEAPON, slots, icon, setup_id);
        Definition {
            value: 25,
            burden: 200,
            scale: is_for_fists.then_some(0.8),
            damage: Some(damage),
            damage_variance: Some(0.5),
            damage_type: Some(damage_type.bits()),
            weapon_skill: Some(skill as u32),
            weapon_time: Some(weapon_time),
            weapon_type: Some(weapon_type as u32),
            attack_type: Some(attacks),
            melee_defense: is_for_fists.then_some(5),
            combat_use: Some(CombatUse::Melee as u8),
            hooks: Some(HookType::WALL.bits()),
            use_text: Some(format!(
                "Use Oil of Rendering on this weapon to create an Academy {kind}."
            )),
            short_description: Some(format!(
                "A basic {} forged in the Strathelar Training Academy. This item can be {is_put} on an item hook.",
                kind.to_lowercase()
            )),
            ..colored(clothing_id, 4, weapon)
        }
    };
    let book = |class, name: &str, icon, setup_id, max_pages| Definition {
        kind: ItemType::WRITABLE.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::BOOK)
            .bits(),
        use_radius: Some(1.0),
        max_stack: 1,
        max_pages: Some(max_pages),
        ..food(class, name, None, icon, setup_id)
    };
    let letter = |class| Definition {
        behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::BOOK).bits(),
        value: 10,
        burden: 5,
        bonded: Some(BondedStatus::Bonded as u8),
        description: Some("Double-click this note to read it.".into()),
        ..book(class, "Letter From Home", 0x106F, 0x0200_0155, 1)
    };
    let kept = |description: &str, definition| Definition {
        attuned: Some(AttunedStatus::Attuned as u8),
        bonded: Some(BondedStatus::Bonded as u8),
        description: Some(description.into()),
        ..definition
    };
    let bound = |quest: &str, description: &str, definition| Definition {
        quest: Some(quest.into()),
        quest_wait: stamps::temporary_wait(quest),
        ..kept(description, definition)
    };
    let needs =
        |kind: WieldRequirement, what: u32, least: u32| format!("{} {what} {least}", kind as u32);
    let casting = |spells: &str, definition| Definition {
        spells: Some(spells.into()),
        spellcraft: Some(100),
        difficulty: Some(0),
        max_mana: Some(1000),
        mana_rate: Some(0.033_333_3),
        ..definition
    };
    // They all cast Impenetrability II (1482) on themselves.
    // Their colors go with what retail sent about these: in the client's data, they pick the
    // palettes that the ones in the captures had.
    let pathwarden_armor = |class,
                            part: &str,
                            spells,
                            slots,
                            coverage: CoverageMask,
                            burden,
                            icons| {
        let (icon, setup_id, clothing_id) = icons;
        let name = format!("Pathwarden {part}");
        let armor = Definition {
            value: 0,
            burden,
            coverage: Some(coverage.bits()),
            ..protecting(
                120,
                [1.3, 1.0, 1.0, 0.4, 0.4, 0.6, 0.4],
                ArmorType::Metal,
                wearable(class, &name, ItemType::ARMOR, slots, icon, setup_id),
            )
        };
        kept(
            "This piece of armor has been provided to newcomers to Dereth by the Pathwardens.  Once you have found superior armor, you can turn this piece back in to the Pathwardens in Holtburg, Yaraq, Shoushi and Sanamar for additional useful items.",
            casting(spells, clothing(clothing_id, 20, 0.66, armor)),
        )
    };
    // The cooldown was the same for all 49 kinds of such items in the captures.
    let contract = |class, name: &str, contract: ContractId, description: &str| Definition {
        kind: ItemType::GEM.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE).bits(),
        target_kind: Some(ItemType::CREATURE.bits()),
        icon_effects: Some(IconHighlight::POISONED.bits()),
        value: 100,
        burden: 0,
        max_stack: 1,
        bonded: Some(BondedStatus::Bonded as u8),
        contract: Some(contract as u32),
        cooldown_id: Some(100),
        cooldown: Some(2.0),
        description: Some(description.into()),
        ..food(class, name, None, 0x6FD9, 0x0200_0155)
    };
    let scroll = |class, name: &str, icon, spell, spell_name: &str, does: &str| Definition {
        kind: ItemType::WRITABLE.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE).bits(),
        value: 1,
        burden: 30,
        max_stack: 1,
        scale: Some(1.5),
        spell: Some(spell),
        description: Some(format!("Inscribed spell: {spell_name}\n{does}")),
        ..food(class, name, None, icon, 0x0200_018A)
    };
    // What they do is the client's text.
    let dispel_scroll = |class, name: &str, icon, spell| {
        let (school, level) = match spell {
            3193 | 3194 => ("Life", 7),
            4345 | 4346 => ("Life", 8),
            3185 => ("Creature", 7),
            _ => ("Creature", 8),
        };
        let is_for_other = [3193, 4345].contains(&spell);
        let whom = if is_for_other { "Other" } else { "Self" };
        let does = format!(
            "Dispels 3-6 negative {school} Magic enchantments of level {level} or lower from the {}.",
            if is_for_other { "target" } else { "caster" },
        );
        let (value, spell_name) = match level {
            7 => (1000, format!("Eradicate {school} Magic {whom}")),
            _ => (
                60_000,
                format!("Incantation of Nullify {school} Magic {whom}"),
            ),
        };
        Definition {
            value,
            ..scroll(class, name, icon, spell, &spell_name, &does)
        }
    };
    // What monsters leave sometimes, see `monsters`. Nobody has a use for them here yet.
    let trophy = |class, name: &str, icon, setup_id, scale, value, burden| Definition {
        kind: ItemType::MISC.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE).bits(),
        usable: Some(Usable::SOURCE_UNUSABLE.bits()),
        scale,
        value,
        burden,
        max_stack: 1,
        ..food(class, name, None, icon, setup_id)
    };
    // Trade notes, which all had this in common in the captures.
    let note = |class, icon, value: u32| {
        let amount = grouped(value.into());
        Definition {
            plural: Some(format!("Trade Notes ({amount})")),
            kind: ItemType::PROMISSORY_NOTE.bits(),
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            max_stack: 250,
            bonded: Some(BondedStatus::Bonded as u8),
            ..trophy(
                class,
                &format!("Trade Note ({amount})"),
                icon,
                0x0200_0155,
                None,
                value,
                1,
            )
        }
    };
    // The same for those that are used on something else.
    let part = |target_kind: ItemType, trophy| Definition {
        usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_CONTAINED).bits()),
        target_kind: Some(target_kind.bits()),
        ..trophy
    };
    let seeds = |class| Definition {
        short_description: Some(
            "A few small seeds, found on a Shreth. They do not seem to have any apparent use."
                .into(),
        ),
        ..trophy(
            class,
            "Little Green Seeds",
            0x20D8,
            0x0200_0A8A,
            Some(1.6),
            50,
            5,
        )
    };
    // A gem that casts a spell and is used up. All but its spellcraft, its mana and the text is
    // from the captures, where the client also showed half of its mana. The rest is from ACE World,
    // as nobody examined one.
    let magic_gem = |class, name: &str, icon, color, spell, text: &str| Definition {
        kind: ItemType::GEM.bits(),
        usable: Some(Usable::SOURCE_CONTAINED.bits()),
        target_kind: Some(ItemType::CREATURE.bits()),
        icon_effects: Some(IconHighlight::MAGICAL.bits()),
        hooks: Some((HookType::FLOOR | HookType::YARD).bits()),
        spell: Some(spell),
        spellcraft: Some(210),
        difficulty: Some(0),
        max_mana: Some(200),
        mana: Some(100),
        short_description: Some(text.into()),
        ..colored(
            0x1000_010B,
            color,
            trophy(class, name, icon, 0x0200_0179, None, 200, 10),
        )
    };
    // Gems that change skills and attributes. All of it is from the captures, apart from which file
    // their colors come from, which is ACE World's.
    let altering = |class, name: &str, setup_id, color, icon, text: &str| Definition {
        usable: Some(Usable::SOURCE_CONTAINED.bits()),
        sounds: None,
        effects: None,
        attuned: Some(AttunedStatus::Attuned as u8),
        bonded: Some(BondedStatus::Bonded as u8),
        use_text: Some(text.into()),
        ..colored(
            0x1000_010B,
            color,
            trophy(class, name, icon, setup_id, None, 0, 10),
        )
    };
    let raising_gem = |class, name, icon, text| altering(class, name, 0x0200_0E48, 8, icon, text);
    let lowering_gem = |class, name, icon, text| altering(class, name, 0x0200_0E47, 14, icon, text);
    // All of it is from the captures, apart from `augmentation`, which clients aren't told.
    let augmenting = |class, name: &str, augmentation, cost, text: &str| Definition {
        usable: Some(Usable::SOURCE_CONTAINED.bits()),
        attuned: Some(AttunedStatus::Attuned as u8),
        bonded: Some(BondedStatus::Bonded as u8),
        use_text: Some(text.into()),
        augmentation: Some(augmentation),
        augmentation_cost: Some(cost),
        ..trophy(class, name, 0x5A8A, 0x0200_0179, None, 0, 50)
    };
    // Nobody ever has one: whoever buys it gets the spell. The captures had them in 1,035 windows of
    // vendors. Only the setup is from ACE World.
    let service = |class, name: &str, value, spell| Definition {
        kind: ItemType::SERVICE.bits(),
        behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
        usable: Some(Usable::SOURCE_UNUSABLE.bits()),
        value,
        burden: 0,
        max_stack: 1,
        spell: Some(spell),
        ..food(class, name, None, 0x1D4F, 0x0200_00EB)
    };
    // For casting spells, see `components`.
    let component = |class, name: &str, icon, setup_id| Definition {
        kind: ItemType::SPELL_COMPONENTS.bits(),
        behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
        usable: Some(Usable::SOURCE_UNUSABLE.bits()),
        ..food(class, name, None, icon, setup_id)
    };
    // The captures have them attuned, and that no vendor buys them. That they're bonded too
    // is from ACE World.
    let focus = |class, name: &str, icon, color, description: &str| Definition {
        kind: ItemType::MISC.bits(),
        behavior: (ObjectDescriptionFlag::INSCRIBABLE
            | ObjectDescriptionFlag::ATTACKABLE
            | ObjectDescriptionFlag::REQUIRES_PACK_SLOT)
            .bits(),
        usable: Some(
            (Usable::SOURCE_CONTAINED | Usable::SOURCE_VIEWED | Usable::SOURCE_REMOTE).bits(),
        ),
        icon_overlay: Some(icon),
        scale: Some(1.75),
        value: 500,
        burden: 400,
        max_stack: 1,
        attuned: Some(AttunedStatus::Attuned as u8),
        bonded: Some(BondedStatus::Bonded as u8),
        sellable: Some(0),
        description: Some(description.into()),
        ..colored(
            0x1000_019B,
            color,
            food(class, name, None, icon, 0x0200_0151),
        )
    };
    // Without optimization, a function has room on the stack for each item that it makes, so
    // this is in two parts. Some lines are too long for rustfmt, which would only add braces.
    #[rustfmt::skip]
    let first = || vec![
        restoring(
            CurVitalId::CurrentStamina,
            4,
            food(258, "Apple", None, 0x1049, 0x0200_00EB),
        ),
        restoring(
            CurVitalId::CurrentStamina,
            6,
            Definition {
                value: 5,
                burden: 35,
                ..food(259, "Bread", Some("Loaves of Bread"), 0x103F, 0x0200_0176)
            },
        ),
        potion(
            377,
            "Potion of Healing",
            Some("Potions of Healing"),
            0x32D6,
            170,
            CurVitalId::CurrentHealth,
            14,
        ),
        potion(
            378,
            "Stamina Potion",
            None,
            0x32DB,
            75,
            CurVitalId::CurrentStamina,
            17,
        ),
        potion(
            379,
            "Mana Potion",
            None,
            0x32E2,
            170,
            CurVitalId::CurrentMana,
            2,
        ),
        healing_kit(628, "Handy Healing Kit", 0x32EF, 10, 20, 50),
        healing_kit(629, "Adept Healing Kit", 0x32F0, 50, 25, 75),
        Definition {
            kind: ItemType::MONEY.bits(),
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            usable: Some(Usable::SOURCE_UNUSABLE.bits()),
            sounds: None,
            effects: None,
            value: 1,
            burden: 0,
            max_stack: 25_000,
            ..food(273, "Pyreal", None, 0x229F, 0x0200_0B77)
        },
        Definition {
            kind: ItemType::CONTAINER.bits(),
            behavior: (ObjectDescriptionFlag::OPENABLE
                | ObjectDescriptionFlag::INSCRIBABLE
                | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            usable: Some(
                (Usable::SOURCE_CONTAINED | Usable::SOURCE_VIEWED | Usable::SOURCE_REMOTE).bits(),
            ),
            value: 65,
            burden: 15,
            max_stack: 1,
            items_capacity: Some(24),
            ..colored(0x1000_0179, 21, food(166, "Sack", None, 0x1A82, 0x0200_0181))
        },
        // Retail's had 12 pages.
        Definition {
            plural: Some("Guides to Chat".into()),
            behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::BOOK).bits(),
            use_radius: Some(0.3),
            scale: Some(1.22),
            value: 0,
            burden: 5,
            ..book(29328, "Guide to Chat", 0x12D5, 0x0200_0153, 12)
        },
        Definition {
            value: 450,
            burden: 460,
            ..book(364, "Book", 0x12D5, 0x0200_0153, 50)
        },
        Definition {
            value: 10,
            burden: 25,
            ..book(365, "Parchment", 0x1310, 0x0200_0155, 1)
        },
        drink(restoring(
            CurVitalId::CurrentStamina,
            4,
            Definition {
                value: 2,
                ..colored(
                    0x1000_021C,
                    2,
                    food(4746, "Water", Some("Flasks of Water"), 0x1CA8, 0x0200_00AB),
                )
            },
        )),
        Definition {
            value: 3,
            ..ingredient(4761, "Flour", "Bags of Flour", 0x1A07, 0x0200_0606)
        },
        Definition {
            value: 5,
            ..ingredient(4760, "Dough", "Batches of Dough", 0x1A02, 0x0200_0600)
        },
        // Retail's could also hang on a hook in a house.
        Definition {
            plural: None,
            behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            value: 50,
            burden: 150,
            max_stack: 1,
            ..ingredient(4754, "Baking Pan", "", 0x1A29, 0x0200_0601)
        },
        dye_pot(LAPYAN_DYE_POT, "Lapyan Dye Pot", "Lapyan Dye Pots", 0x2352, 88, "fair blue lapyan"),
        dye_pot(
            HENNACIN_DYE_POT,
            "Hennacin Dye Pot",
            "Hennacin Dye Pots",
            0x2351,
            85,
            "dark red hennacin",
        ),
        // Only its model is from ACE World.
        Definition {
            plural: None,
            behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            value: 50,
            burden: 150,
            max_stack: 1,
            target_kind: Some(
                (ItemType::FOOD | ItemType::MISC | ItemType::CRAFT_COOKING_BASE).bits(),
            ),
            sellable: Some(0),
            use_text: Some("This item is used in cooking.".into()),
            ..ingredient(COOKING_POT, "Cooking Pot", "", 0x1A2A, 0x0200_0594)
        },
        restoring(
            CurVitalId::CurrentStamina,
            9,
            Definition {
                value: 22,
                burden: 75,
                ..food(4709, "Apple Pie", Some("Apple Pies"), 0x19F6, 0x0200_060A)
            },
        ),
        Definition {
            value: 40,
            burden: 135,
            damage: Some(4),
            damage_variance: Some(0.75),
            damage_type: Some((DamageType::SLASHING | DamageType::PIERCING).bits()),
            weapon_skill: Some(SkillId::LightWeapons as u32),
            weapon_time: Some(20),
            weapon_type: Some(WeaponType::Dagger as u32),
            // As in the captures. ACE's can also strike once.
            attack_type: Some(STRIKES_TWICE),
            combat_use: Some(CombatUse::Melee as u8),
            hooks: Some(HookType::WALL.bits()),
            ..colored(
                0x1000_0147,
                20,
                wearable(
                    314,
                    "Dagger",
                    ItemType::MELEE_WEAPON,
                    EquipMask::MELEE_WEAPON,
                    0x15CC,
                    0x0200_012F,
                ),
            )
        },
        // What new characters who fight with two hands start with.
        Definition {
            value: 340,
            burden: 550,
            damage: Some(8),
            damage_variance: Some(0.6),
            damage_type: Some(DamageType::SLASHING.bits()),
            weapon_skill: Some(TWO_HANDED),
            weapon_time: Some(50),
            weapon_type: Some(WeaponType::TwoHanded as u32),
            attack_type: Some(SLASHES),
            cleaving: Some(2),
            combat_use: Some(CombatUse::TwoHanded as u8),
            hooks: Some(HookType::WALL.bits()),
            use_text: Some(
                "Use Oil of Rendering on this weapon to create an Academy Spadone.".into(),
            ),
            short_description: Some(
                "A basic two handed spadone forged in the Strathelar Training Academy. This item can be used on an item hook.".into(),
            ),
            base_palette: Some(0x0400_1A25),
            ..colored(
                0x1000_0764,
                4,
                wearable(
                    TRAINING_SPADONE,
                    "Training Spadone",
                    ItemType::MELEE_WEAPON,
                    BOTH_HANDS,
                    0x6B80,
                    0x0200_130B,
                ),
            )
        },
        Definition {
            scale: Some(0.5),
            value: 1100,
            burden: 420,
            combat_use: Some(CombatUse::Shield as u8),
            hooks: Some(HookType::WALL.bits()),
            ..protecting(
                10,
                [1.0, 0.8, 1.2, 0.6, 0.6, 1.0, 0.6],
                ArmorType::Leather,
                colored(
                    0x1000_015F,
                    8,
                    wearable(
                        44,
                        "Buckler",
                        ItemType::ARMOR,
                        EquipMask::SHIELD,
                        0x1426,
                        0x0200_0162,
                    ),
                ),
            )
        },
        // The cap's armor, and that of the shoes, is from the captures.
        cloth(20, clothing(
            0x1000_0009,
            18,
            0.4,
            Definition {
                value: 1010,
                burden: 23,
                coverage: Some(CoverageMask::HEAD.bits()),
                hooks: Some(HookType::WALL.bits()),
                ..wearable(
                    118,
                    "Cloth Cap",
                    ItemType::CLOTHING,
                    EquipMask::HEAD,
                    0x1357,
                    0x0200_00D3,
                )
            },
        )),
        clothing(
            0x1000_0001,
            8,
            0.2,
            Definition {
                value: 15,
                burden: 75,
                // Retail's didn't cover the abdomen, although it's worn there.
                coverage: Some(
                    (CoverageMask::CHEST_UNDERWEAR
                        | CoverageMask::UPPER_ARMS_UNDERWEAR
                        | CoverageMask::LOWER_ARMS_UNDERWEAR)
                        .bits(),
                ),
                ..wearable(
                    130,
                    "Shirt",
                    ItemType::CLOTHING,
                    EquipMask::CHEST_UNDERWEAR
                        | EquipMask::ABDOMEN_UNDERWEAR
                        | EquipMask::UPPER_ARMS_UNDERWEAR
                        | EquipMask::LOWER_ARMS_UNDERWEAR,
                    0x0FF0,
                    0x0200_00D4,
                )
            },
        ),
        clothing(
            0x1000_0002,
            11,
            0.275,
            Definition {
                value: 30,
                burden: 135,
                coverage: Some(
                    (CoverageMask::ABDOMEN_UNDERWEAR
                        | CoverageMask::UPPER_LEGS_UNDERWEAR
                        | CoverageMask::LOWER_LEGS_UNDERWEAR)
                        .bits(),
                ),
                ..wearable(
                    127,
                    "Pants",
                    ItemType::CLOTHING,
                    EquipMask::ABDOMEN_UNDERWEAR
                        | EquipMask::UPPER_LEGS_UNDERWEAR
                        | EquipMask::LOWER_LEGS_UNDERWEAR,
                    0x0FEA,
                    0x0200_00DD,
                )
            },
        ),
        cloth(20, clothing(
            0x1000_001F,
            4,
            0.6,
            Definition {
                value: 1040,
                burden: 90,
                coverage: Some(CoverageMask::FEET.bits()),
                ..wearable(
                    SHOES,
                    "Shoes",
                    ItemType::CLOTHING,
                    EquipMask::FEET,
                    0x0FBD,
                    0x0200_00DE,
                )
            },
        )),
        // The rest of what new characters can choose, with the names and values that the
        // captures had.
        hat(119, "Cowl", 1010, (0x0200_0268, 0x1000_000A), (0x1703, 2, 0.3)),
        hat(128, "Qafiya", 1020, (0x0200_00DC, 0x1000_001C), (0x1228, 9, 0.0)),
        hat(135, "Turban", 1008, (0x0200_01A7, 0x1000_0020), (0x1715, 14, 0.7)),
        hat(5894, "Fez", 1010, (0x0200_070B, 0x1000_0192), (0x1B71, 88, 0.8)),
        hat(5901, "Kasa", 1010, (0x0200_070C, 0x1000_0199), (0x1B7B, 4, 0.85)),
        hat(31236, "Beret", 5, (0x0200_131B, 0x1000_05AC), (0x4A41, 2, 0.4)),
        shirt(2587, "Loose Shirt", (15, 75), (0x0200_00D4, 0x1000_00FA), (0x0FF1, 9, 0.0)),
        shirt(2588, "Flared Shirt", (15, 75), (0x0200_00D4, 0x1000_00FB), (0x0FF1, 9, 0.0)),
        shirt(2589, "Smock", (15, 75), (0x0200_00D4, 0x1000_00FC), (0x0FED, 2, 0.1)),
        shirt(2590, "Baggy Shirt", (15, 75), (0x0200_00D4, 0x1000_00FD), (0x0FEF, 4, 0.55)),
        shirt(2591, "Puffy Shirt", (15, 75), (0x0200_00D4, 0x1000_00FE), (0x0FF3, 14, 0.95)),
        shirt(31239, "Poet's Shirt", (30, 75), (0x0200_01A6, 0x1000_05AD), (0x4A84, 2, 0.55)),
        tunic(134, "Tunic", 0x1000_0003, (0x0FF0, 8, 0.8)),
        tunic(2592, "Puffy Tunic", 0x1000_0100, (0x0FED, 1, 0.55)),
        tunic(2593, "Loose Tunic", 0x1000_0101, (0x0FF1, 9, 0.1)),
        tunic(2594, "Flared Tunic", 0x1000_0102, (0x0FF0, 8, 0.2)),
        tunic(2595, "Baggy Tunic", 0x1000_0103, (0x0FF0, 8, 0.65)),
        vest(124, "Jerkin", 0x1000_001D, (0x0FEF, 4, 0.3)),
        // It says that its armor level is 0, also a plain one that isn't from a corpse: all 53 captured
        // ones did, except while a spell made it higher. ACE World has 0 too.
        protecting(
            0,
            [0.8, 0.8, 1.0, 0.2, 0.2, 0.1, 0.2],
            ArmorType::Cloth,
            vest(DOUBLET, "Doublet", 0x1000_00FF, (0x0FF2, 3, 0.3)),
        ),
        pants(2597, "Flared Pants", 0x1000_00F2, (0x0FE8, 9, 0.0)),
        pants(2598, "Baggy Pants", 0x1000_00F3, (0x0FEA, 16, 1.0)),
        pants(2599, "Trousers", 0x1000_00F4, (0x0FE7, 8, 0.45)),
        pants(2600, "Pantaloons", 0x1000_00F5, (0x0FEA, 14, 0.1)),
        pants(2601, "Loose Pants", 0x1000_00F6, (0x0FE8, 9, 0.0)),
        breeches(2602, "Loose Breeches", 0x1000_00F7, (0x0FE6, 4, 0.8)),
        breeches(2603, "Baggy Breeches", 0x1000_00F8, (0x0FE8, 9, 0.0)),
        breeches(2604, "Wide Breeches", 0x1000_00F9, (0x0FF5, 2, 0.75)),
        short_pants(
            31238,
            "Viamontian Leggings",
            CoverageMask::UPPER_LEGS_UNDERWEAR | MORE_COVERAGE,
            (30, 135),
            (0x0200_00DD, 0x1000_05AE),
            (0x4A69, 10, 0.3),
        ),
        leather(130, ArmorType::Leather, shoes(
            (115, "Leather Boots"),
            ItemType::ARMOR,
            EquipMask::LOWER_LEGS_UNDERWEAR | EquipMask::FEET,
            (1100, 420),
            (0x0200_00D0, 0x1000_0007),
            (0x16E1, 2, 0.3),
        )),
        cloth(20, shoes(
            (133, "Slippers"),
            ItemType::CLOTHING,
            EquipMask::FEET,
            (1040, 90),
            (0x0200_00DE, 0x1000_001F),
            (0x170A, 2, 0.8),
        )),
        leather(10, ArmorType::Cloth, shoes(
            (31237, "Loafers"),
            ItemType::CLOTHING,
            EquipMask::FEET,
            (40, 90),
            (0x0200_131C, 0x1000_05B0),
            (0x4AAF, 10, 0.3),
        )),
        leather(20, ArmorType::StuddedLeather, shoes(
            (31249, "Viamontian Laced Boots"),
            ItemType::CLOTHING,
            EquipMask::LOWER_LEGS_UNDERWEAR | EquipMask::FEET,
            (50, 420),
            (0x0200_131D, 0x1000_05AF),
            (0x4AC5, 2, 0.0),
        )),
        // The rest of what new characters start with, see `starting`.
        // Only Olthoi have the first two. What they do is from ACE World.
        Definition {
            kind: ItemType::MISC.bits(),
            behavior: (ObjectDescriptionFlag::INSCRIBABLE
                | ObjectDescriptionFlag::ATTACKABLE
                | ObjectDescriptionFlag::HEALER)
                .bits(),
            usable: Some(
                (Usable::SOURCE_CONTAINED | Usable::TARGET_SELF | Usable::TARGET_REMOTE).bits(),
            ),
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_underlay: Some(0x5B0C),
            sounds: None,
            effects: None,
            value: 1,
            burden: 5,
            max_stack: 1,
            max_uses: Some(100),
            healing_bonus: Some(70),
            healing_factor: Some(2.5),
            attuned: Some(AttunedStatus::Attuned as u8),
            bonded: Some(BondedStatus::Bonded as u8),
            description: Some("Use this item to recover your Health.".into()),
            ..food(HEALING_TISSUE, "Olthoi Fibrous Healing Tissue", None, 0x6EB6, 0x0200_02FA)
        },
        Definition {
            value: 1,
            burden: 50,
            attuned: Some(AttunedStatus::Attuned as u8),
            bonded: Some(BondedStatus::Bonded as u8),
            use_text: Some("Use this item to drink it.".into()),
            ..drink(restoring(
                CurVitalId::CurrentHealth,
                100,
                colored(
                    0x1000_0168,
                    14,
                    Definition {
                        kind: ItemType::MISC.bits(),
                        ..food(ACIDIC_INFUSION, "Acidic Infusion", None, 0x6EA9, 0x0200_00AB)
                    },
                ),
            ))
        },
        restoring(
            CurVitalId::CurrentStamina,
            9,
            Definition {
                value: 22,
                burden: 75,
                ..food(VIAMONT_TOAST, "Viamont Toast", Some("Pieces of Viamont Toast"), 0x1A57, 0x0200_0176)
            },
        ),
        letter(LETTER_FROM_ALUVIA),
        letter(LETTER_FROM_GHARUN),
        letter(LETTER_FROM_THE_SHO),
        letter(LETTER_FROM_VIAMONT),
        letter(LETTER_TO_A_SHADOW),
        letter(LETTER_TO_A_GEARKNIGHT),
        Definition {
            value: 1300,
            burden: 690,
            combat_use: Some(CombatUse::Shield as u8),
            hooks: Some(HookType::WALL.bits()),
            ..protecting(
                20,
                [1.0, 0.8, 1.2, 0.6, 0.6, 1.0, 0.6],
                ArmorType::Leather,
                colored(
                    0x1000_015E,
                    4,
                    wearable(
                        ROUND_SHIELD,
                        "Round Shield",
                        ItemType::ARMOR,
                        EquipMask::SHIELD,
                        0x142D,
                        0x0200_0162,
                    ),
                ),
            )
        },
        Definition {
            scale: Some(1.2),
            ..training(
                TRAINING_BATTLE_AXE,
                "Battle Axe",
                0x1642,
                0x0200_0125,
                0x1000_0143,
                SkillId::HeavyWeapons,
                (10, DamageType::SLASHING, 35, WeaponType::Axe),
            )
        },
        training(
            TRAINING_MACE,
            "Mace",
            0x1624,
            0x0200_013A,
            0x1000_0150,
            SkillId::HeavyWeapons,
            (10, DamageType::BLUDGEONING, 45, WeaponType::Mace),
        ),
        Definition {
            scale: Some(1.2),
            ..training(
                TRAINING_HAND_AXE,
                "Hand Axe",
                0x1B11,
                0x0200_0127,
                0x1000_017D,
                SkillId::LightWeapons,
                (9, DamageType::SLASHING, 0, WeaponType::Axe),
            )
        },
        Definition {
            burden: 50,
            ..training(
                TRAINING_DIRK,
                "Dirk",
                0x2901,
                0x0200_0E49,
                0x1000_0415,
                SkillId::HeavyWeapons,
                (10, SLASHES_AND_PIERCES, 25, WeaponType::Dagger),
            )
        },
        // Nobody examined this one in the captures, so its damage and time are from ACE World. In 6
        // of 14 cases, it had another icon (0x16B1).
        Definition {
            burden: 100,
            scale: Some(0.67),
            palette_template: Some(22),
            base_palette: Some(0x0400_1E9C),
            ..training(
                TRAINING_STICK,
                "Stick",
                0x60EA,
                0x0200_1449,
                0x1000_0625,
                SkillId::HeavyWeapons,
                (10, DamageType::BLUDGEONING, 35, WeaponType::Staff),
            )
        },
        Definition {
            burden: 50,
            ..training(
                TRAINING_CESTUS,
                "Cestus",
                0x1A49,
                0x0200_061D,
                0x1000_0175,
                SkillId::HeavyWeapons,
                (8, DamageType::BLUDGEONING, 25, WeaponType::Unarmed),
            )
        },
        training(
            TRAINING_KEN,
            "Ken",
            0x1660,
            0x0200_0147,
            0x1000_013B,
            SkillId::HeavyWeapons,
            (10, SLASHES_AND_PIERCES, 35, WeaponType::Sword),
        ),
        // Only from ACE World.
        Definition {
            burden: 600,
            ..training(
                TRAINING_TRIDENT,
                "Trident",
                0x1D46,
                0x0200_0144,
                0x1000_0138,
                SkillId::HeavyWeapons,
                (10, DamageType::PIERCING, 35, WeaponType::Spear),
            )
        },
        // Nobody examined this one in the captures, so what it does is from ACE World.
        Definition {
            burden: 50,
            ..training(
                TRAINING_DAGGER,
                "Dagger",
                0x15D4,
                0x0200_012F,
                0x1000_0147,
                SkillId::LightWeapons,
                (9, SLASHES_AND_PIERCES, 25, WeaponType::Dagger),
            )
        },
        // Only from ACE World.
        Definition {
            burden: 400,
            scale: Some(0.67),
            ..training(
                TRAINING_STAFF,
                "Staff",
                0x16B1,
                0x0200_013D,
                0x1000_0153,
                SkillId::LightWeapons,
                (9, DamageType::BLUDGEONING, 35, WeaponType::Staff),
            )
        },
        // As the dagger.
        Definition {
            burden: 50,
            palette_template: Some(21),
            base_palette: Some(0x0400_1A24),
            ..training(
                TRAINING_KNUCKLES,
                "Knuckles",
                0x5CB2,
                0x0200_13CA,
                0x1000_060A,
                SkillId::LightWeapons,
                (7, DamageType::BLUDGEONING, 25, WeaponType::Unarmed),
            )
        },
        Definition {
            scale: Some(1.1),
            ..training(
                TRAINING_BROAD_SWORD,
                "Broad Sword",
                0x1660,
                0x0200_0146,
                0x1000_013A,
                SkillId::LightWeapons,
                (9, SLASHES_AND_PIERCES, 35, WeaponType::Sword),
            )
        },
        Definition {
            burden: 50,
            ..training(
                TRAINING_KNIFE,
                "Knife",
                0x161A,
                0x0200_0139,
                0x1000_014F,
                SkillId::FinesseWeapons,
                (9, SLASHES_AND_PIERCES, 25, WeaponType::Dagger),
            )
        },
        Definition {
            burden: 100,
            scale: Some(0.67),
            palette_template: Some(21),
            base_palette: Some(0x0400_1D8C),
            ..training(
                TRAINING_BASTONE,
                "Bastone",
                0x5CA8,
                0x0200_13C5,
                0x1000_0609,
                SkillId::FinesseWeapons,
                (9, DamageType::BLUDGEONING, 35, WeaponType::Staff),
            )
        },
        Definition {
            burden: 50,
            palette_template: Some(21),
            short_description: Some(
                "Basic handwraps forged in the Strathelar Training Academy. This item can be used on an item hook.".into(),
            ),
            base_palette: Some(0x0400_1A24),
            ..training(
                TRAINING_HANDWRAPS,
                "Handwraps",
                0x7154,
                0x0200_1B43,
                0x1000_0820,
                SkillId::FinesseWeapons,
                (7, DamageType::BLUDGEONING, 25, WeaponType::Unarmed),
            )
        },
        Definition {
            scale: Some(1.1),
            ..training(
                TRAINING_SHORT_SWORD,
                "Short Sword",
                0x1674,
                0x0200_0148,
                0x1000_013C,
                SkillId::FinesseWeapons,
                (9, SLASHES_AND_PIERCES, 35, WeaponType::Sword),
            )
        },
        // As the dagger.
        training(
            TRAINING_DABUS,
            "Dabus",
            0x15CA,
            0x0200_013B,
            0x1000_0151,
            SkillId::FinesseWeapons,
            (9, DamageType::BLUDGEONING, 25, WeaponType::Mace),
        ),
        // As the dagger.
        Definition {
            burden: 150,
            ..training(
                TRAINING_BUDIAQ,
                "Budiaq",
                0x1656,
                0x0200_0144,
                0x1000_0138,
                SkillId::FinesseWeapons,
                (9, DamageType::PIERCING, 25, WeaponType::Spear),
            )
        },
        Definition {
            scale: Some(1.2),
            ..training(
                TRAINING_TUNGI,
                "Tungi",
                0x1688,
                0x0200_01FA,
                0x1000_013E,
                SkillId::FinesseWeapons,
                (9, DamageType::SLASHING, 35, WeaponType::Axe),
            )
        },
        // Only from ACE World, but for the skill: there it's one that the game no longer had. What
        // the Oil of Rendering makes of it, an Academy Club, needs Light Weapons.
        Definition {
            value: 100,
            burden: 350,
            scale: Some(1.25),
            ..training(
                TRAINING_CLUB,
                "Club",
                0x15B7,
                0x0200_012B,
                0x1000_0131,
                SkillId::LightWeapons,
                (9, DamageType::BLUDGEONING, 40, WeaponType::Mace),
            )
        },
        // The same goes for this one and the Academy Spear.
        Definition {
            burden: 600,
            ..training(
                TRAINING_SPEAR,
                "Spear",
                0x164D,
                0x0200_0144,
                0x1000_0138,
                SkillId::LightWeapons,
                (6, DamageType::PIERCING, 35, WeaponType::Spear),
            )
        },
        // TODO: retail's also had an inscription by the one who made it, "Crafted by
        // my own hand in the third year of our exile.".
        Definition {
            value: 0,
            burden: 940,
            damage: Some(13),
            damage_variance: Some(0.5),
            damage_type: Some(DamageType::SLASHING.bits()),
            weapon_skill: Some(SkillId::LightWeapons as u32),
            weapon_time: Some(60),
            weapon_type: Some(WeaponType::Axe as u32),
            attack_type: Some(SLASHES),
            combat_use: Some(CombatUse::Melee as u8),
            ..bound(
                stamps::AXE_QUEST,
                "A rough-hewn forestry axe.",
                colored(
                    0x1000_0143,
                    20,
                    wearable(
                        5027,
                        "Brogord's Axe",
                        ItemType::MELEE_WEAPON,
                        EquipMask::MELEE_WEAPON,
                        0x1639,
                        0x0200_0125,
                    ),
                ),
            )
        },
        Definition {
            behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::BOOK).bits(),
            value: 0,
            burden: 10,
            ..bound(
                stamps::LETTER_QUEST,
                "A very old, torn and stained letter, penned in a hasty hand.",
                book(30492, "Letter to Ryndya", 0x1310, 0x0200_0155, 1),
            )
        },
        // What monsters leave has values of its own. Where those replace the ones here, these
        // are from ACE World. Of the girth's colors, only these give the palettes that the
        // one in the captures had.
        clothing(
            0x1000_0041,
            39,
            1.0,
            Definition {
                value: 1350,
                burden: 466,
                coverage: Some(CoverageMask::ABDOMEN.bits()),
                ..protecting(
                    100,
                    [1.2, 1.0, 0.8, 0.6, 0.6, 0.5, 0.4],
                    ArmorType::Chainmail,
                    wearable(
                        CHAINMAIL_GIRTH,
                        "Chainmail Girth",
                        ItemType::ARMOR,
                        EquipMask::ABDOMEN,
                        0x12EE,
                        0x0200_00D7,
                    ),
                )
            },
        ),
        // What they protect from, their usual burden, looks and slots are captured. Everything that random
        // treasure replaces is from ACE World: the value, the armor level and the color. No capture shows
        // the shade of the usual color.
        clothing(
            0x1000_0048,
            4,
            0.5,
            Definition {
                value: 160,
                burden: 350,
                coverage: Some(CoverageMask::ABDOMEN.bits()),
                ..protecting(
                    90,
                    [1.2, 1.1, 1.0, 0.4, 0.7, 0.3, 0.4],
                    ArmorType::StuddedLeather,
                    wearable(
                        STUDDED_LEATHER_GIRTH,
                        "Studded Leather Girth",
                        ItemType::ARMOR,
                        EquipMask::ABDOMEN,
                        0x12F1,
                        0x0200_00D7,
                    ),
                )
            },
        ),
        clothing(
            0x1000_0015,
            20,
            0.5,
            Definition {
                value: 1850,
                burden: 1515,
                coverage: Some((CoverageMask::UPPER_LEGS | CoverageMask::LOWER_LEGS).bits()),
                ..protecting(
                    100,
                    [1.2, 1.0, 0.8, 0.6, 0.6, 0.5, 0.4],
                    ArmorType::Chainmail,
                    wearable(
                        CHAINMAIL_LEGGINGS,
                        "Chainmail Leggings",
                        ItemType::ARMOR,
                        EquipMask::UPPER_LEGS | EquipMask::LOWER_LEGS,
                        0x0FC6,
                        0x0200_01A8,
                    ),
                )
            },
        ),
        clothing(
            0x1000_0026,
            20,
            0.5,
            Definition {
                value: 1500,
                burden: 932,
                coverage: Some(CoverageMask::CHEST.bits()),
                ..protecting(
                    100,
                    [1.2, 1.0, 0.8, 0.6, 0.6, 0.5, 0.4],
                    ArmorType::Chainmail,
                    wearable(
                        CHAINMAIL_BREASTPLATE,
                        "Chainmail Breastplate",
                        ItemType::ARMOR,
                        EquipMask::CHEST,
                        0x1B37,
                        0x0200_00D2,
                    ),
                )
            },
        ),
        clothing(
            0x1000_0239,
            4,
            0.5,
            Definition {
                value: 210,
                burden: 750,
                coverage: Some(CoverageMask::FEET.bits()),
                ..protecting(
                    130,
                    [1.2, 1.1, 1.0, 0.4, 0.4, 0.2, 0.4],
                    ArmorType::StuddedLeather,
                    wearable(
                        STEEL_TOED_BOOTS,
                        "Steel Toed Boots",
                        ItemType::ARMOR,
                        EquipMask::FEET | EquipMask::LOWER_LEGS_UNDERWEAR,
                        0x1DA8,
                        0x0200_08CB,
                    ),
                )
            },
        ),
        // ACE World calls them Gloves.
        cloth(20, clothing(
            0x1000_0008,
            9,
            0.5,
            Definition {
                value: 15,
                burden: 38,
                coverage: Some(CoverageMask::HANDS.bits()),
                ..wearable(
                    CLOTH_GLOVES,
                    "Cloth Gloves",
                    ItemType::CLOTHING,
                    EquipMask::HANDS,
                    0x16D6,
                    0x0200_00D8,
                )
            },
        )),
        Definition {
            value: 360,
            burden: 800,
            damage: Some(11),
            damage_variance: Some(0.93),
            damage_type: Some(DamageType::SLASHING.bits()),
            weapon_skill: Some(SkillId::HeavyWeapons as u32),
            weapon_time: Some(60),
            weapon_type: Some(WeaponType::Axe as u32),
            attack_type: Some(SLASHES),
            combat_use: Some(CombatUse::Melee as u8),
            hooks: Some(HookType::WALL.bits()),
            ..colored(
                0x1000_0144,
                4,
                wearable(
                    WAR_AXE,
                    "War Axe",
                    ItemType::MELEE_WEAPON,
                    EquipMask::MELEE_WEAPON,
                    0x254F,
                    0x0200_0126,
                ),
            )
        },
        // What it weighs and how fast it is are captured, as ACE World has 550 and 45 for that. So is
        // its size: ACE World makes it a fifth larger. No plain one was worth what ACE World says,
        // 500, so that's our own fit: see `treasure::DETAILS`.
        Definition {
            value: 360,
            burden: 750,
            damage: Some(10),
            damage_variance: Some(0.68),
            damage_type: Some(SLASHES_AND_PIERCES.bits()),
            weapon_skill: Some(SkillId::HeavyWeapons as u32),
            weapon_time: Some(35),
            weapon_type: Some(WeaponType::Spear as u32),
            attack_type: Some(THRUSTS_AND_SLASHES),
            combat_use: Some(CombatUse::Melee as u8),
            hooks: Some(HookType::WALL.bits()),
            base_palette: Some(0x0400_1E9C),
            ..colored(
                0x1000_0626,
                4,
                wearable(
                    SPINE_GLAIVE,
                    "Spine Glaive",
                    ItemType::MELEE_WEAPON,
                    EquipMask::MELEE_WEAPON,
                    0x60E3,
                    0x0200_144A,
                ),
            )
        },
        Definition {
            value: 275,
            burden: 960,
            damage: Some(0),
            damage_variance: Some(0.0),
            damage_type: Some(DamageType::empty().bits()),
            weapon_skill: Some(SkillId::MissleWeapons as u32),
            weapon_time: Some(60),
            weapon_type: Some(WeaponType::Crossbow as u32),
            damage_factor: Some(1.8),
            missile_speed: Some(24.9),
            combat_use: Some(CombatUse::Missile as u8),
            ammunition_type: Some(AmmoType::BOLT.bits()),
            hooks: Some(HookType::WALL.bits()),
            ..colored(
                0x1000_0133,
                4,
                wearable(
                    LIGHT_CROSSBOW,
                    "Light Crossbow",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::MISSILE_WEAPON,
                    0x15B6,
                    0x0200_012D,
                ),
            )
        },
        Definition {
            kind: ItemType::TINKERING_TOOL.bits(),
            behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::INSCRIBABLE).bits(),
            value: 10,
            burden: 10,
            max_stack: 1,
            hooks: Some(HookType::WALL.bits()),
            use_text: Some("Use to salvage materials from treasure items.".into()),
            short_description: Some(
                "A tool used to extract materials from treasure items.".into(),
            ),
            ..food(UST, "Ust", None, 0x26BA, 0x0200_0D5C)
        },
        lockpick(513, "Plain Lockpick", 0x1D6C, 200, 20, 0),
        lockpick(514, "Excellent Lockpick", 0x1D68, 750, 35, 10),
        // These are from the captures, apart from what the lockpick adds.
        lockpick(545, "Reliable Lockpick", 0x1D6D, 400, 35, 0),
        mana_stone(27331, "Minor Mana Stone", 0x32CE, 0x0200_04B9, 250, 0.1, 0.025),
        mana_stone(2434, "Lesser Mana Stone", 0x32CF, 0x0200_04B7, 500, 0.25, 0.05),
        Definition {
            scale: Some(0.33),
            value: 500,
            burden: 10,
            short_description: Some("A concentrated lead pea.".into()),
            ..colored(0x1000_0109, 79, component(8329, "Lead Pea", 0x1E6B, 0x0200_030B))
        },
        // Each has its own name, value and number of units.
        salvage(Definition {
            target_kind: Some((ItemType::ARMOR | ItemType::CLOTHING).bits()),
            icon_overlay: Some(0x26D5),
            use_text: Some(FOR_ARMOR.into()),
            short_description: Some(
                "A bar of steel material salvaged from old items.".into(),
            ),
            ..colored(0x1000_03CE, 13, food(STEEL_BAG, "Salvaged Steel", None, 0x26C3, 0x0200_0181))
        }),
        salvage(Definition {
            target_kind: Some(
                (ItemType::MELEE_WEAPON
                    | ItemType::ARMOR
                    | ItemType::CLOTHING
                    | ItemType::JEWELRY
                    | ItemType::MISC
                    | ItemType::MISSILE_WEAPON
                    | ItemType::GEM
                    | ItemType::CASTER)
                    .bits(),
            ),
            icon_overlay: Some(0x26D3),
            use_text: Some("Apply this material to a treasure-generated item to reduce the item's value by 25%.".into()),
            short_description: Some(
                "A bundle of pine material salvaged from old items.".into(),
            ),
            ..colored(0x1000_03CE, 8, food(PINE_BAG, "Salvaged Pine", None, 0x26C1, 0x0200_0181))
        }),
        full_bag(
            FULL_GRANITE_BAG,
            (0x361E, 14),
            ItemType::MELEE_WEAPON | ItemType::MISSILE_WEAPON,
            "Apply this material to a treasure-generated weapon to improve the weapon's variance by 20%.",
            "A bag of granite material salvaged from old items.",
        ),
        full_bag(
            FULL_STEEL_BAG,
            (0x3619, 13),
            ItemType::ARMOR | ItemType::CLOTHING,
            FOR_ARMOR,
            "A bag of steel material salvaged from old items.",
        ),
        // Nobody here has one, so only the operator can give it. All but the color is from the
        // captures. That's from ACE World.
        Definition {
            bonded: Some(BondedStatus::Bonded as u8),
            description: None,
            short_description: Some(
                "Chips of fire opal material salvaged from old items.".into(),
            ),
            ..full_bag(
                FULL_FIRE_OPAL_BAG,
                (0x361F, 2),
                ItemType::MELEE_WEAPON | ItemType::MISSILE_WEAPON | ItemType::CASTER,
                "Apply this material to a treasure-generated weapon or magic-casting implement to imbue the target with Crippling Blow. Crippling Blow increases the amount of damage that the item does when it critically hits its opponent. The amount of extra damage depends on the attack skill of the wielder.",
                "",
            )
        },
        // ACE World says that the bow weighs 400, and that it doesn't change the damage of its
        // arrows. What an arrow does is from there too.
        Definition {
            value: 25,
            burden: 100,
            damage: Some(0),
            damage_variance: Some(0.0),
            damage_type: Some(DamageType::empty().bits()),
            weapon_skill: Some(SkillId::MissleWeapons as u32),
            weapon_time: Some(40),
            weapon_type: Some(WeaponType::Bow as u32),
            damage_factor: Some(0.8),
            missile_speed: Some(22.5),
            combat_use: Some(CombatUse::Missile as u8),
            ammunition_type: Some(AmmoType::ARROW.bits()),
            ..colored(
                0x1000_0130,
                4,
                wearable(
                    TRAINING_SHORTBOW,
                    "Training Shortbow",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::MISSILE_WEAPON,
                    0x15A2,
                    0x0200_0129,
                ),
            )
        },
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            value: 1,
            burden: 7,
            max_stack: 1000,
            damage: Some(9),
            damage_variance: Some(0.25),
            damage_type: Some(DamageType::PIERCING.bits()),
            combat_use: Some(CombatUse::Ammo as u8),
            ammunition_type: Some(AmmoType::ARROW.bits()),
            ..colored(
                0x1000_034F,
                4,
                wearable(
                    TRAINING_ARROW,
                    "Arrow",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::AMMUNITION,
                    0x10E6,
                    0x0200_0124,
                ),
            )
        },
        // The captures show what this one and the atlatl weigh, how fast they are, that they
        // change the damage as the bow does, and what a quarrel and a dart do. ACE World has
        // other numbers for the weights and that change of the damage.
        Definition {
            value: 25,
            burden: 300,
            damage: Some(0),
            damage_variance: Some(0.0),
            damage_type: Some(DamageType::empty().bits()),
            weapon_skill: Some(SkillId::MissleWeapons as u32),
            weapon_time: Some(70),
            weapon_type: Some(WeaponType::Crossbow as u32),
            damage_factor: Some(0.8),
            missile_speed: Some(22.5),
            combat_use: Some(CombatUse::Missile as u8),
            ammunition_type: Some(AmmoType::BOLT.bits()),
            ..colored(
                0x1000_0133,
                4,
                wearable(
                    TRAINING_CROSSBOW,
                    "Light Training Crossbow",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::MISSILE_WEAPON,
                    0x15B6,
                    0x0200_012D,
                ),
            )
        },
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            value: 1,
            burden: 7,
            max_stack: 1000,
            damage: Some(12),
            damage_variance: Some(0.25),
            damage_type: Some(DamageType::PIERCING.bits()),
            combat_use: Some(CombatUse::Ammo as u8),
            ammunition_type: Some(AmmoType::BOLT.bits()),
            ..colored(
                0x1000_0352,
                4,
                wearable(
                    TRAINING_QUARREL,
                    "Quarrel",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::AMMUNITION,
                    0x10C0,
                    0x0200_012A,
                ),
            )
        },
        Definition {
            value: 25,
            burden: 100,
            damage: Some(0),
            damage_variance: Some(0.0),
            damage_type: Some(DamageType::empty().bits()),
            weapon_skill: Some(SkillId::MissleWeapons as u32),
            weapon_time: Some(20),
            weapon_type: Some(WeaponType::Thrown as u32),
            damage_factor: Some(0.8),
            missile_speed: Some(22.5),
            combat_use: Some(CombatUse::Missile as u8),
            ammunition_type: Some(AmmoType::DART.bits()),
            ..colored(
                0x1000_0350,
                4,
                wearable(
                    TRAINING_ATLATL,
                    "Training Atlatl",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::MISSILE_WEAPON,
                    0x2374,
                    0x0200_0BB9,
                ),
            )
        },
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            value: 1,
            burden: 7,
            max_stack: 1000,
            damage: Some(14),
            damage_variance: Some(0.25),
            damage_type: Some(DamageType::PIERCING.bits()),
            combat_use: Some(CombatUse::Ammo as u8),
            ammunition_type: Some(AmmoType::DART.bits()),
            ..colored(
                0x1000_0351,
                4,
                wearable(
                    TRAINING_DART,
                    "Atlatl Dart",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::AMMUNITION,
                    0x2375,
                    0x0200_0BBA,
                ),
            )
        },
        // All of this is from the captures, but its speed in the air is ACE's
        // `DefaultProjectileSpeed`. In retail, it depended on who threw it, and nobody knows how.
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            value: 3,
            burden: 6,
            max_stack: 100,
            damage: Some(8),
            damage_variance: Some(0.25),
            damage_type: Some(DamageType::PIERCING.bits()),
            weapon_skill: Some(SkillId::MissleWeapons as u32),
            weapon_time: Some(10),
            weapon_type: Some(WeaponType::Thrown as u32),
            missile_speed: Some(20.0),
            combat_use: Some(CombatUse::Missile as u8),
            ..wearable(
                THROWING_DAGGER,
                "Throwing Dagger",
                ItemType::MISSILE_WEAPON,
                EquipMask::MISSILE_WEAPON,
                0x10C6,
                0x0200_012E,
            )
        },
        // A monster holds this. Its looks are from the captures, and the rest is from ACE World,
        // apart from the time: with 0, monsters reload as fast as in the captures, which isn't
        // so with ACE's 20. In retail, it was destroyed with whoever had it. So that no player
        // can ever wield it, it doesn't say here in which slots it would go.
        Definition {
            value: 140,
            burden: 980,
            damage: Some(0),
            damage_variance: Some(0.0),
            damage_type: Some(DamageType::empty().bits()),
            weapon_skill: Some(SkillId::MissleWeapons as u32),
            weapon_time: Some(0),
            weapon_type: Some(WeaponType::Bow as u32),
            damage_factor: Some(1.5),
            missile_speed: Some(27.3),
            scale: Some(1.1),
            combat_use: Some(CombatUse::Missile as u8),
            ammunition_type: Some(AmmoType::ARROW.bits()),
            slots: None,
            ..colored(
                0x1000_012F,
                20,
                wearable(
                    YUMI,
                    "Yumi",
                    ItemType::MISSILE_WEAPON,
                    EquipMask::MISSILE_WEAPON,
                    0x1590,
                    0x0200_0128,
                ),
            )
        },
        // For casting spells. This is from ACE World.
        Definition {
            target_kind: Some(ItemType::CREATURE.bits()),
            value: 25,
            burden: 50,
            clothing_id: Some(0x1000_0442),
            hooks: Some(HookType::WALL.bits()),
            use_text: Some("Use Oil of Rendering on this weapon to create an Academy Wand.".into()),
            short_description: Some(
                "A basic wand forged in the Strathelar Training Academy. This item can be used on an item hook.".into(),
            ),
            ..wearable(
                12748,
                "Training Wand",
                ItemType::CASTER,
                EquipMask::WAND,
                0x2A3C,
                0x0200_0ED7,
            )
        },
        // From ACE World, and the same as in the captures.
        Definition {
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            value: 1000,
            burden: 50,
            hooks: Some(HookType::WALL.bits()),
            // Willpower Self VI, Focus Self VI and War Magic Mastery Self VI. Only the second
            // is in `spells` so far.
            spells: Some("1450 1426 634".into()),
            spellcraft: Some(225),
            magic_skill: Some(SkillId::WarMagic as u32),
            magic_skill_level: Some(200),
            max_mana: Some(1500),
            mana_rate: Some(0.05),
            mana_conversion: Some(0.05),
            description: Some(
                "An orb of the type carried by the Yalaini Order of Hieromancers, as an emblem of their station.".into(),
            ),
            ..colored(
                0x1000_029B,
                61,
                wearable(
                    9064,
                    "Hieromancer's Orb",
                    ItemType::CASTER,
                    EquipMask::WAND,
                    0x1F87,
                    0x0200_09E5,
                ),
            )
        },
        // From ACE World. The captures don't have this one, nor the six for other kinds of damage.
        Definition {
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_effects: Some(IconHighlight::ACID.bits()),
            scale: Some(0.6),
            damage_type: Some(DamageType::ACID.bits()),
            spell_damage: Some(1.02),
            value: 200,
            burden: 50,
            hooks: Some(HookType::WALL.bits()),
            base_palette: Some(0x0400_195D),
            ..colored(
                0x1000_0588,
                8,
                wearable(
                    27881,
                    "Searing Orb",
                    ItemType::CASTER,
                    EquipMask::WAND,
                    0x1532,
                    0x0200_11F0,
                ),
            )
        },
        // How it's colored, its usual value and the gesture are from ACE World, and the rest is as in the
        // captures. Some of these have spells, such as the Staff of Frost, but only as values of
        // the single item: see `own`.
        Definition {
            usable: Some(Usable::SOURCE_UNUSABLE.bits()),
            target_kind: Some(ItemType::CREATURE.bits()),
            scale: Some(0.8),
            value: 200,
            burden: 50,
            hooks: Some(HookType::WALL.bits()),
            gesture: Some(Command::UseMagicStaff as u32),
            ..colored(
                0x1000_0154,
                4,
                wearable(
                    STAFF,
                    "Staff",
                    ItemType::CASTER,
                    EquipMask::WAND,
                    0x16A7,
                    0x0200_024E,
                ),
            )
        },
        // The next four need something before someone can wield them. All about them is from the
        // captures, apart from where they go, and what they're made of, which is from ACE World.
        Definition {
            requirements: Some(needs(WieldRequirement::RawSkill, SkillId::HeavyWeapons as u32, 250)),
            scale: Some(2.0),
            value: 750,
            burden: 5000,
            damage: Some(27),
            damage_variance: Some(0.5),
            damage_type: Some(DamageType::SLASHING.bits()),
            weapon_skill: Some(SkillId::HeavyWeapons as u32),
            weapon_time: Some(120),
            weapon_type: Some(WeaponType::Axe as u32),
            attack_type: Some(SLASHES),
            combat_use: Some(CombatUse::Melee as u8),
            hooks: Some(HookType::WALL.bits()),
            ..colored(
                0x1000_0144,
                20,
                wearable(
                    540,
                    "Lugian Axe",
                    ItemType::MELEE_WEAPON,
                    EquipMask::MELEE_WEAPON,
                    0x2556,
                    0x0200_0126,
                ),
            )
        },
        // Impenetrability V, and two spells that protect from fire and cold
        Definition {
            requirements: Some(needs(WieldRequirement::Skill, SkillId::Leadership as u32, 170)),
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            value: 12500,
            burden: 240,
            coverage: Some((CoverageMask::CHEST | CoverageMask::UPPER_ARMS).bits()),
            spells: Some("1485 2618 2619".into()),
            spellcraft: Some(250),
            difficulty: Some(120),
            max_mana: Some(1320),
            mana_rate: Some(0.033),
            short_description: Some(
                "This chain mail shirt has been modified with a silken lining. It seems to breath better and offer better protection from heat and cold".into(),
            ),
            ..clothing(
                0x1000_0472,
                2,
                1.0,
                protecting(
                    210,
                    [1.1, 0.8, 0.9, 0.75, 0.75, 0.4, 0.4],
                    ArmorType::Chainmail,
                    wearable(
                        24174,
                        "Jaleh's Chain Shirt",
                        ItemType::ARMOR,
                        EquipMask::CHEST | EquipMask::UPPER_ARMS,
                        0x2AE2,
                        0x0200_01C3,
                    ),
                ),
            )
        },
        Definition {
            requirements: Some(needs(WieldRequirement::RawAttrib, 1, 200)), // Strength
            sellable: Some(0),
            value: 6000,
            burden: 1550,
            coverage: Some(
                (CoverageMask::CHEST
                    | CoverageMask::ABDOMEN
                    | CoverageMask::UPPER_ARMS
                    | CoverageMask::LOWER_ARMS)
                    .bits(),
            ),
            // The two spaces are retail's.
            description: Some(
                "A chestplate worn by Lugian Renegades.  The armor is brutally simplistic, and sturdily crafted.".into(),
            ),
            ..clothing(
                0x1000_02C8,
                14,
                0.66,
                protecting(
                    380,
                    [1.0, 1.0, 1.0, 0.75, 0.75, 0.8, 1.3],
                    ArmorType::Metal,
                    wearable(
                        27453,
                        "Renegade Hauberk",
                        ItemType::ARMOR,
                        EquipMask::CHEST
                            | EquipMask::ABDOMEN
                            | EquipMask::UPPER_ARMS
                            | EquipMask::LOWER_ARMS,
                        0x3351,
                        0x0200_00D4,
                    ),
                ),
            )
        },
        Definition {
            requirements: Some(needs(WieldRequirement::Level, 1, 30)),
            bonded: Some(BondedStatus::Bonded as u8),
            sellable: Some(0),
            value: 1610,
            burden: 1375,
            coverage: Some(CoverageMask::ABDOMEN.bits()),
            ..clothing(
                0x1000_0183,
                24,
                0.6,
                protecting(
                    210,
                    [1.3, 1.0, 1.0, 0.8, 0.8, 0.8, 0.5],
                    ArmorType::Metal,
                    wearable(
                        14838,
                        "Greater Celdon Shadow Girth",
                        ItemType::ARMOR,
                        EquipMask::ABDOMEN,
                        0x2467,
                        0x0200_00D7,
                    ),
                ),
            )
        },
    ];
    // As in the captures, apart from the clothing files, which are from ACE World. The value was another
    // for each, and these are those of one that could only get to level 1 and had the same effect. What
    // makes each one different is in `cloaks`.
    let cloak = |class, name: &str, icon, clothing_id, value| Definition {
        icon_overlay: Some(cloaks::icon_overlay(cloaks::USUAL_MAX_LEVEL)),
        icon_effects: Some(IconHighlight::MAGICAL.bits()),
        value,
        burden: 75,
        requirements: Some(cloaks::requirements(cloaks::USUAL_MAX_LEVEL)),
        coverage: Some(cloaks::COVERAGE.bits()),
        clothing_id: Some(clothing_id),
        ..protecting(
            0,
            [0.8, 0.8, 1.0, 0.2, 0.2, 0.1, 0.2],
            ArmorType::None,
            wearable(
                class,
                name,
                ItemType::CLOTHING,
                cloaks::SLOT,
                icon,
                0x0200_1B2A,
            ),
        )
    };
    #[rustfmt::skip]
    let rest = || vec![
        cloak(PLAIN_CLOAK, "Cloak", 0x7090, 0x1000_07E7, 49),
        cloak(CHEVRON_CLOAK, "Chevron Cloak", 0x709D, 0x1000_07EC, 45),
        Definition {
            value: 10,
            burden: 4,
            ..colored(0x1000_0109, 79, component(691, "Lead Scarab", 0x13E7, 0x0200_030B))
        },
        Definition {
            value: 100,
            burden: 4,
            ..colored(0x1000_0109, 19, component(686, "Copper Scarab", 0x13E4, 0x0200_030B))
        },
        Definition {
            value: 250,
            burden: 4,
            ..colored(0x1000_0109, 20, component(688, "Silver Scarab", 0x13E9, 0x0200_030B))
        },
        Definition {
            value: 50,
            burden: 4,
            ..colored(0x1000_0109, 80, component(689, "Iron Scarab", 0x13E6, 0x0200_030B))
        },
        Definition {
            value: 500,
            burden: 4,
            ..colored(0x1000_0109, 21, component(687, "Gold Scarab", 0x13E5, 0x0200_030B))
        },
        Definition {
            value: 1000,
            burden: 4,
            ..colored(0x1000_0109, 8, component(690, "Pyreal Scarab", 0x13E8, 0x0200_030B))
        },
        Definition {
            value: 10_000,
            burden: 4,
            ..colored(0x1000_0109, 18, component(8897, "Platinum Scarab", 0x1F61, 0x0200_030B))
        },
        Definition {
            value: 15_000,
            burden: 4,
            ..colored(0x1000_0109, 24, component(37155, "Mana Scarab", 0x67A5, 0x0200_030B))
        },
        Definition {
            value: 100,
            burden: 4,
            ..colored(0x1000_0109, 61, component(7299, "Diamond Scarab", 0x1CE9, 0x0200_030B))
        },
        Definition {
            value: 5,
            burden: 4,
            ..colored(0x1000_0107, 82, component(7581, "Chorizite", 0x1D0F, 0x0200_0309))
        },
        Definition {
            value: 22,
            burden: 6,
            max_stack: 1000,
            clothing_id: Some(0x1000_03AF),
            ..component(20631, "Prismatic Taper", 0x262A, 0x0200_03F5)
        },
        focus(
            15268,
            "Foci of Enchantment",
            0x207C,
            2,
            "A foci used to cast spells from the School of the Left Hand.",
        ),
        focus(
            15269,
            "Foci of Artifice",
            0x1F97,
            13,
            "A foci used to cast spells from the School of the Right Hand.",
        ),
        // The space at the end is retail's.
        focus(
            15270,
            "Foci of Verdancy",
            0x20C3,
            8,
            "A foci used to cast spells from the School of the Heart. ",
        ),
        focus(
            15271,
            "Foci of Strife",
            0x1F64,
            14,
            "A foci used to cast spells from the School of the Arm.",
        ),
        // What it looks like is from 105 captured ones, and the text from ACE World.
        Definition {
            icon_overlay: Some(0x6E7A),
            ..focus(
                43173,
                "Foci of Shadow",
                0x1F64,
                13,
                "A foci used to cast spells from the School of the Shadow.",
            )
        },
        // These two are for buying a house: see `houses`.
        Definition {
            kind: ItemType::MISC.bits(),
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            usable: Some(Usable::SOURCE_UNUSABLE.bits()),
            use_radius: Some(1.0),
            scale: Some(2.5),
            value: 100,
            burden: 5,
            ..food(
                11710,
                "Writ of Refuge",
                Some("Writs of Refuge"),
                0x22DD,
                0x0200_0B8B,
            )
        },
        Definition {
            scale: Some(0.4),
            value: 50,
            burden: 225,
            slots: None,
            ..colored(
                0x1000_0178,
                20,
                wearable(
                    3672,
                    "Iron Heart",
                    ItemType::MISC,
                    EquipMask::empty(),
                    0x1A5B,
                    0x0200_0181,
                ),
            )
        },
        // Retail's Barkeeper Wilomine in Holtburg sold these three. The texts are from
        // ACE's world data (v0.9.296), as nobody examined one in the captures.
        contract(
            44900,
            "Contract for Drudge Hideout",
            ContractId::Contract191DrudgeHideout,
            "Alfrin needs a brave warrior to retrieve his stolen supplies.",
        ),
        contract(
            44902,
            "Contract for Holtburg Redoubt",
            ContractId::Contract192HoltburgRedoubt,
            "Worcer needs help in retrieving lost items from the Holtburg Redoubt.",
        ),
        // Retail spelled it like this.
        contract(
            44907,
            "Contract for Facilty Hub",
            ContractId::Contract199FacilityHub,
            "At level 10, use the yellow gem in your pack to go to the Facilty Hub.",
        ),
        // Only the operator can give this one so far. In ACE World, Hanadi the Barkeeper sells
        // it, in a dungeon. All of this is from there too (v0.9.296).
        Definition {
            setup_id: 0x0200_0C79,
            use_text: Some("Recommended Level: 15".into()),
            ..contract(
                51222,
                "Contract for Golem Hunters: Mud Golem Sludge Lord",
                ContractId::Contract279GolemHuntersMudGolemSludgeLord,
                "Defeat Mud Golem Sludge Lords.",
            )
        },
        // What Aun Akuarea gives. All about the token is from ACE's world data (v0.9.296).
        Definition {
            kind: ItemType::GEM.bits(),
            behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            usable: Some(Usable::SOURCE_UNUSABLE.bits()),
            value: 0,
            burden: 5,
            max_stack: 1,
            attuned: Some(AttunedStatus::Attuned as u8),
            bonded: Some(BondedStatus::Bonded as u8),
            short_description: Some("An ornate Aun token given by Aun Akuarea in recognition of your hunting prowess. Return this token to him for the title - Mudslinger.".into()),
            ..food(MUDSLINGER_TOKEN, "Mudslinger Title Token", None, 0x2158, 0x0200_0B20)
        },
        // In the captures, 167 of these looked like this, and 74 were examined.
        // TODO: Eating it cast Good Eating (3205) on whoever did, which added 10 to their Melee
        // Defense for 4 hours. Here, nobody can eat it, and it doesn't say that it has a spell.
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            value: 100,
            burden: 75,
            max_stack: 10,
            description: Some("A hearty pudding made from carenzi meat and spices found on the Marescent Plateau.".into()),
            ..food(TASTY_PUDDING, "Tasty Pudding", None, 0x332D, 0x0200_0600)
        },
        // For a new spell, add its scroll here, and its class to what a scrivener sells, in
        // `vendors`. If it's of level I to III, monsters can leave it: add it to
        // `SCROLLS_OF_LEVEL` in `treasure`, too.
        // The class, name, icon and spell are from what the scriveners near Holtburg sold in the
        // captures. So are the texts, unless there's a note.
        Definition {
            value: 20,
            ..scroll(
                2903,
                "Scroll of Lifestone Recall",
                0x3441,
                1635,
                "Lifestone Recall",
                "Transports the caster to the Lifestone to which they have previously linked.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                20618,
                "Scroll of Lifestone Tie",
                0x3441,
                2644,
                "Lifestone Tie",
                "Links the caster to a targeted Lifestone.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                1564,
                "Scroll of Portal Recall",
                0x3441,
                2645,
                "Portal Recall",
                "Transports the caster to the destination of the last recallable portal the caster traveled through.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                1565,
                "Scroll of Primary Portal Tie",
                0x3441,
                47,
                "Primary Portal Tie",
                "Links the caster to a targeted portal.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                20619,
                "Scroll of Secondary Portal Tie",
                0x3441,
                2646,
                "Secondary Portal Tie",
                "Links the caster to a targeted portal.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                20620,
                "Scroll of Primary Portal Recall",
                0x3441,
                48,
                "Primary Portal Recall",
                "Transports the caster to the destination of the portal last successfully linked to with Primary Portal Tie.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                20621,
                "Scroll of Secondary Portal Recall",
                0x3441,
                2647,
                "Secondary Portal Recall",
                "Transports the caster to the destination of the portal last successfully linked to with Secondary Portal Tie.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                2904,
                "Scroll of Summon Primary Portal I",
                0x3441,
                157,
                "Summon Primary Portal I",
                "Summons a portal that goes to the destination of the caster's linked portal, set with Primary Portal Tie.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                20622,
                "Scroll of Summon Secondary Portal I",
                0x3441,
                2648,
                "Summon Secondary Portal I",
                "Summons a portal that goes to the destination of the caster's linked portal, set with Secondary Portal Tie.",
            )
        },
        scroll(
            1554,
            "Scroll of Harm Other",
            0x3546,
            7,
            "Harm Other I",
            "Drains 4-6 points of the target's Health.",
        ),
        scroll(
            1556,
            "Scroll of Heal Self",
            0x3543,
            6,
            "Heal Self I",
            "Restores 10-25 points of the caster's Health.",
        ),
        scroll(
            1549,
            "Scroll of Armor Other",
            0x3540,
            23,
            "Armor Other I",
            "Increases the target's natural armor by 20 points.",
        ),
        scroll(
            1555,
            "Scroll of Heal Other",
            0x3543,
            5,
            "Heal Other I",
            "Restores 10-25 points of the target's Health.",
        ),
        scroll(
            1584,
            "Scroll of Invulnerability Other",
            0x3373,
            17,
            "Invulnerability Other I",
            "Increases the target's Melee Defense skill by 10 points.",
        ),
        // Nobody examined this one, but those of levels II to VI had the same text.
        scroll(
            1778,
            "Scroll of Imperil Other",
            0x3540,
            25,
            "Imperil Other I",
            "Decreases the target's natural armor by 20 points.",
        ),
        scroll(
            1550,
            "Scroll of Armor Self",
            0x3540,
            24,
            "Armor Self I",
            "Increases the caster's natural armor by 20 points.",
        ),
        scroll(
            1577,
            "Scroll of Fire Protection Self",
            0x3555,
            20,
            "Fire Protection Self I",
            "Reduces damage the caster takes from Fire by 9%.",
        ),
        // Nobody examined this one, but those of levels II to IV had the same text.
        scroll(
            1578,
            "Scroll of Fire Vulnerability Other",
            0x3555,
            21,
            "Fire Vulnerability Other I",
            "Increases damage the target takes from Fire by 10%.",
        ),
        scroll(
            1857,
            "Scroll of Fester Other",
            0x354d,
            171,
            "Fester Other I",
            "Decrease target's natural healing rate by 9%.",
        ),
        scroll(
            1658,
            "Scroll of Regenerate Self",
            0x354d,
            165,
            "Regeneration Self I",
            "Increase caster's natural healing rate by 10%.",
        ),
        scroll(
            1859,
            "Scroll of Drain Health Other I",
            0x3546,
            1237,
            "Drain Health Other I",
            "Drains 25% of the target's Health and gives 200% of it to the caster.",
        ),
        scroll(
            1776,
            "Scroll of Focus Self",
            0x336A,
            1421,
            "Focus Self I",
            "Increases the caster's Focus by 10 points.",
        ),
        scroll(
            1559,
            "Scroll of Weakness Other",
            0x337A,
            3,
            "Weakness Other I",
            "Decreases the target's Strength by 10 points.",
        ),
        // Nobody examined this one, but those of levels III to VI had the same text.
        scroll(
            3725,
            "Scroll of Magic Yield Other",
            0x3371,
            280,
            "Magic Yield Other I",
            "Decreases the target's Magic Defense skill by 10 points.",
        ),
        // Nobody examined this one either. The text is that of levels II to VI, with the points
        // of Willpower Other I. Retail wrote "Self" there.
        scroll(
            1837,
            "Scroll of Willpower Self",
            0x3377,
            1445,
            "Willpower Self I",
            "Increases the caster's Self by 10 points.",
        ),
        // Nor this one. The text is that of Invulnerability Other I, with "caster".
        scroll(
            1585,
            "Scroll of Invulnerability Self",
            0x3373,
            18,
            "Invulnerability Self I",
            "Increases the caster's Melee Defense skill by 10 points.",
        ),
        scroll(
            1588,
            "Aura of Blood Drinker Self",
            0x342F,
            35,
            "Aura of Blood Drinker Self I",
            "Increases a weapon's damage value by 2 points.",
        ),
        scroll(
            1885,
            "Aura of Heartseeker Self", // As retail wrote it
            0x3434,
            1587,
            "Aura of Heart Seeker Self I",
            "Increases a weapon's Attack Skill modifier by 2.5 percentage points.",
        ),
        scroll(
            1880,
            "Aura of Defender Self",
            0x3432,
            1599,
            "Aura of Defender Self I",
            "Increases the Melee Defense skill modifier of a weapon or magic caster by 3%.",
        ),
        scroll(
            1895,
            "Aura of Swift Killer Self",
            0x3444,
            49,
            "Aura of Swift Killer Self I",
            "Improves a weapon's speed by 10 points.",
        ),
        scroll(
            1896,
            "Aura of Hermetic Link Self",
            0x3440,
            1475,
            "Aura of Hermetic Link Self I",
            "Increases a magic casting implement's mana conversion bonus by 10%.",
        ),
        scroll(
            28002,
            "Aura of Spirit Drinker Self",
            0x3442,
            3253,
            "Aura of Spirit Drinker Self I",
            "Increases the elemental damage bonus of an elemental magic caster by 1%.",
        ),
        Definition {
            value: 5,
            ..scroll(
                2782,
                "Aura of Blood Drinker Self II",
                0x342F,
                1612,
                "Aura of Blood Drinker Self II",
                "Increases a weapon's damage value by 4 points.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                2783,
                "Aura of Blood Drinker Self III",
                0x342F,
                1613,
                "Aura of Blood Drinker Self III",
                "Increases a weapon's damage value by 8 points.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                2784,
                "Aura of Blood Drinker Self IV",
                0x342F,
                1614,
                "Aura of Blood Drinker Self IV",
                "Increases a weapon's damage value by 12 points.",
            )
        },
        scroll(
            1552,
            "Scroll of Blade Bane",
            0x3429,
            37,
            "Blade Bane I",
            "Increases a shield or piece of armor's resistance to slashing damage by 10%. Target yourself to cast this spell on all of your equipped armor.",
        ),
        scroll(
            1887,
            "Scroll of Impenetrability",
            0x3435,
            51,
            "Impenetrability I",
            "Improves a shield or piece of armor's armor value by 20 points. Target yourself to cast this spell on all of your equipped armor.",
        ),
        scroll(
            1589,
            "Scroll of Blood Loather",
            0x3430,
            36,
            "Blood Loather I",
            "Decreases a weapon's damage value by 2 points.",
        ),
        scroll(
            1879,
            "Scroll of Brittlemail",
            0x3431,
            1487,
            "Brittlemail I",
            "Worsens a shield or piece of armor's armor value by 20 points.",
        ),
        scroll(
            1891,
            "Scroll of Lure Blade",
            0x343E,
            1606,
            "Lure Blade I",
            "Decreases the Melee Defense skill modifier of a weapon or magic caster by 3%.",
        ),
        scroll(
            1894,
            "Scroll of Strengthen Lock",
            0x3446,
            1575,
            "Strengthen Lock I",
            "Increases a lock's resistance to picking by 10 points.",
        ),
        scroll(
            1898,
            "Scroll of Weaken Lock",
            0x3446,
            1581,
            "Weaken Lock I",
            "Decreases a lock's resistance to picking by 10 points.",
        ),
        // Only the operator can give this one so far: vendors elsewhere sold it.
        Definition {
            value: 1000,
            ..scroll(
                2902,
                "Scroll of Weaken Lock VI",
                0x3446,
                1586,
                "Weaken Lock VI",
                "Decreases a lock's resistance to picking by 150 points.",
            )
        },
        // Nobody is known to have sold these six, so only the operator can give them. In the
        // captures, players had those of level VII about 150 times each, and that for Creature Magic of
        // level VIII once. The other two are from ACE World.
        dispel_scroll(27237, "Scroll of Eradicate Life Magic Self", 0x3547, 3194),
        dispel_scroll(37724, "Inscription of Nullify Life Magic Self", 0x3427, 4346),
        dispel_scroll(27234, "Scroll of Eradicate Creature Magic Self", 0x3427, 3185),
        dispel_scroll(37721, "Inscription of Nullify Creature Magic Self", 0x3427, 4337),
        dispel_scroll(27236, "Scroll of Eradicate Life Magic Other", 0x3547, 3193),
        dispel_scroll(37723, "Inscription of Nullify Life Magic Other", 0x3427, 4345),
        scroll(
            1785,
            "Scroll of Revitalize Self",
            0x3542,
            1177,
            "Revitalize Self I",
            "Restores 15-35 points of the caster's Stamina.",
        ),
        scroll(
            1862,
            "Scroll of Health to Mana Self",
            0x354F,
            1278,
            "Health to Mana Self I",
            "Drains one-half of the caster's Health and gives 90% of that to his/her Mana (maximum of 50).",
        ),
        scroll(
            1872,
            "Scroll of Stamina to Health Self",
            0x3552,
            1664,
            "Stamina to Health Self I",
            "Drains one-half of the caster's Stamina and gives 90% of that to his/her Health (maximum of 50).",
        ),
        scroll(
            1874,
            "Scroll of Stamina to Mana Self",
            0x3550,
            1676,
            "Stamina to Mana Self I",
            "Drains one-half of the caster's Stamina and gives 90% of that to his/her Mana (maximum of 50).",
        ),
        // The texts of these are those of the client's spells.
        scroll(
            1638,
            "Scroll of Acid Stream",
            0x35A2,
            58,
            "Acid Stream I",
            "Shoots a stream of acid at the target. The stream does 16-31 points of acid damage to the first thing it hits.",
        ),
        scroll(
            1569,
            "Scroll of Flame Bolt",
            0x359E,
            27,
            "Flame Bolt I",
            "Shoots a bolt of flame at the target.  The bolt does 16-31 points of fire damage to the first thing it hits.",
        ),
        scroll(
            8920,
            "Scroll of Flame Streak",
            0x359E,
            1796,
            "Flame Streak I",
            "Sends a bolt of flame streaking towards the target.  The bolt does 16-31 points of fire damage to the first thing it hits.",
        ),
        scroll(
            21302,
            "Scroll of Flame Arc I",
            0x359E,
            2739,
            "Flame Arc I",
            "Shoots a bolt of flame at the target.  The bolt does 16-30 points of fire damage to the first thing it hits.",
        ),
        scroll(
            43310,
            "Scroll of Nether Bolt",
            0x6E71,
            5349,
            "Nether Bolt I",
            "Shoots a bolt of nether at the target. The bolt does 21-52 points of nether damage to the first thing it hits.",
        ),
        scroll(
            43318,
            "Scroll of Nether Streak",
            0x6E71,
            5357,
            "Nether Streak I",
            "Sends a bolt of nether streaking towards the target. The bolt does 10-27 points of nether damage to the first thing it hits.",
        ),
        scroll(
            43302,
            "Scroll of Nether Arc",
            0x6E71,
            5369,
            "Nether Arc I",
            "Shoots a bolt of nether at the target. The bolt does 21-52 points of nether damage to the first thing it hits.",
        ),
        scroll(
            43320,
            "Scroll of Destructive Curse",
            0x6E72,
            5339,
            "Destructive Curse I",
            "The target loses 56 points of health over 30 seconds.",
        ),
        // Its name ends with a space in the captures.
        scroll(
            43329,
            "Scroll of Festering Curse ",
            0x6E73,
            5371,
            "Festering Curse I",
            "The heal rating of the target is decreased by 5.",
        ),
        scroll(
            43338,
            "Scroll of Weakening Curse",
            0x6E76,
            5379,
            "Weakening Curse I",
            "Decreases the target's damage rating by 1.",
        ),
        scroll(
            43286,
            "Scroll of Corrosion",
            0x6E75,
            5387,
            "Corrosion I",
            "Sends a bolt of corrosion towards the target. The bolt does 76 points of damage over 15 seconds.",
        ),
        scroll(
            43294,
            "Scroll of Corruption",
            0x6E75,
            5395,
            "Corruption I",
            "Sends 3 bolts of corruption outward from the caster. Each bolt does 56 points of damage over 30 seconds.",
        ),
        scroll(
            1639,
            "Scroll of Force Bolt",
            0x359B,
            86,
            "Force Bolt I",
            "Shoots a bolt of force at the target. The bolt does 16-31 points of piercing damage to the first thing it hits.",
        ),
        scroll(
            1573,
            "Scroll of Frost Bolt",
            0x3598,
            28,
            "Frost Bolt I",
            "Shoots a bolt of frost at the target. The bolt does 16-31 points of cold damage to the first thing it hits.",
        ),
        scroll(
            1640,
            "Scroll of Lightning Bolt",
            0x3595,
            75,
            "Lightning Bolt I",
            "Shoots a bolt of lighting at the target. The bolt does 16-31 points of electrical damage to the first thing it hits.",
        ),
        scroll(
            1641,
            "Scroll of Shock Wave",
            0x3590,
            64,
            "Shock Wave I",
            "Shoots a shock wave at the target. The wave does 16-31 points of bludgeoning damage to the first thing it hits.",
        ),
        scroll(
            1642,
            "Scroll of Whirling Blade",
            0x35A4,
            92,
            "Whirling Blade I",
            "Shoots a magical blade at the target. The bolt does 16-31 points of slashing damage to the first thing it hits.",
        ),
        // The scrolls of levels II to VIII. In the captures, those up to VI were for sale, and
        // players found the others: that of Flame Bolt at level VIII 4 times, and that of Focus
        // Self once. Nobody examined the former, so its text is that of the client's spell.
        // Scriveners near Holtburg sell those up to IV, see `npcs`, and only the operator can give
        // the others so far.
        Definition {
            value: 5,
            ..scroll(
                5998,
                "Scroll of Flame Bolt II",
                0x359E,
                81,
                "Flame Bolt II",
                "Shoots a bolt of flame at the target.  The bolt does 26-52 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                5999,
                "Scroll of Flame Bolt III",
                0x359E,
                82,
                "Flame Bolt III",
                "Shoots a bolt of flame at the target.  The bolt does 42-84 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                6000,
                "Scroll of Flame Bolt IV",
                0x359E,
                83,
                "Flame Bolt IV",
                "Shoots a bolt of flame at the target.  The bolt does 52-105 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 200,
            ..scroll(
                6001,
                "Scroll of Flame Bolt V",
                0x359E,
                84,
                "Flame Bolt V",
                "Shoots a bolt of flame at the target.  The bolt does 68-136 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                6002,
                "Scroll of Flame Bolt VI",
                0x359E,
                85,
                "Flame Bolt VI",
                "Shoots a bolt of flame at the target.  The bolt does 84-168 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 2000,
            ..scroll(
                20440,
                "Scroll of Ilservian's Flame",
                0x359E,
                2128,
                "Ilservian's Flame",
                "Shoots a bolt of flame at the target.  The bolt does 115-189 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 60_000,
            ..scroll(
                37777,
                "Inscription of Flame Bolt",
                0x359E,
                4439,
                "Incantation of Flame Bolt",
                "Shoots a bolt of flame at the target.  The bolt does 142-204 points of fire damage to the first thing it hits.",
            )
        },
        // The captures have no text of the first one, so it's the client's.
        Definition {
            value: 20,
            ..scroll(
                5492,
                "Scroll of Flame Blast III",
                0x359E,
                115,
                "Flame Blast III",
                "Shoots three bolts of flame outward from the caster. Each bolt does 15-31 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                2927,
                "Scroll of Flame Blast VI",
                0x359E,
                118,
                "Flame Blast VI",
                "Shoots three bolts of flame outward from the caster. Each bolt does 34-69 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                2135,
                "Scroll of Flame Volley III",
                0x359E,
                143,
                "Flame Volley III",
                "Shoots three bolts of flame toward the target. Each bolt does 15-31 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                2930,
                "Scroll of Flame Volley VI",
                0x359E,
                146,
                "Flame Volley VI",
                "Shoots three bolts of flame toward the target. Each bolt does 34-69 points of fire damage to the first thing it hits.",
            )
        },
        Definition {
            value: 5,
            ..scroll(
                1782,
                "Scroll of Focus Self II",
                0x336A,
                1422,
                "Focus Self II",
                "Increases the caster's Focus by 15 points.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                1783,
                "Scroll of Focus Self III",
                0x336A,
                1423,
                "Focus Self III",
                "Increases the caster's Focus by 20 points.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                2679,
                "Scroll of Focus Self IV",
                0x336A,
                1424,
                "Focus Self IV",
                "Increases the caster's Focus by 25 points.",
            )
        },
        Definition {
            value: 200,
            ..scroll(
                2680,
                "Scroll of Focus Self V",
                0x336A,
                1425,
                "Focus Self V",
                "Increases the caster's Focus by 30 points.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                2681,
                "Scroll of Focus Self VI",
                0x336A,
                1426,
                "Focus Self VI",
                "Increases the caster's Focus by 35 points.",
            )
        },
        Definition {
            value: 2000,
            ..scroll(
                20241,
                "Scroll of Inner Calm",
                0x336A,
                2067,
                "Inner Calm",
                "Increases the caster's Focus by 40 points.",
            )
        },
        Definition {
            value: 60_000,
            ..scroll(
                37787,
                "Inscription of Focus Self",
                0x336A,
                4305,
                "Incantation of Focus Self",
                "Increases the caster's Focus by 45 points.",
            )
        },
        // There's none for Incantation of Imperil Other: neither the captures nor ACE World
        // (v0.9.296) have it.
        Definition {
            value: 5,
            ..scroll(
                2702,
                "Scroll of Imperil Other II",
                0x3540,
                1323,
                "Imperil Other II",
                "Decreases the target's natural armor by 50 points.",
            )
        },
        Definition {
            value: 20,
            ..scroll(
                2703,
                "Scroll of Imperil Other III",
                0x3540,
                1324,
                "Imperil Other III",
                "Decreases the target's natural armor by 75 points.",
            )
        },
        Definition {
            value: 100,
            ..scroll(
                2704,
                "Scroll of Imperil Other IV",
                0x3540,
                1325,
                "Imperil Other IV",
                "Decreases the target's natural armor by 100 points.",
            )
        },
        Definition {
            value: 200,
            ..scroll(
                2705,
                "Scroll of Imperil Other V",
                0x3540,
                1326,
                "Imperil Other V",
                "Decreases the target's natural armor by 150 points.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                2706,
                "Scroll of Imperil Other VI",
                0x3540,
                1327,
                "Imperil Other VI",
                "Decreases the target's natural armor by 200 points.",
            )
        },
        Definition {
            value: 2000,
            ..scroll(
                20246,
                "Scroll of Gossamer Flesh",
                0x3540,
                2074,
                "Gossamer Flesh",
                "Decreases the target's natural armor by 225 points.",
            )
        },
        // Only the operator can give these four so far. Nobody examined them in the captures, so
        // their texts are those of the client's spells.
        Definition {
            value: 200,
            ..scroll(
                2905,
                "Scroll of Summon Primary Portal II",
                0x3441,
                158,
                "Summon Primary Portal II",
                "Summons a portal that goes to the destination of the caster's linked portal, set with Primary Portal Tie.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                2906,
                "Scroll of Summon Primary Portal III",
                0x3441,
                1637,
                "Summon Primary Portal III",
                "Summons a portal that goes to the destination of the caster's linked portal, set with Primary Portal Tie.",
            )
        },
        Definition {
            value: 200,
            ..scroll(
                20623,
                "Scroll of Summon Secondary Portal II",
                0x3441,
                2649,
                "Summon Secondary Portal II",
                "Summons a portal that goes to the destination of the caster's linked portal, set with Secondary Portal Tie.",
            )
        },
        Definition {
            value: 1000,
            ..scroll(
                20624,
                "Scroll of Summon Secondary Portal III",
                0x3441,
                2650,
                "Summon Secondary Portal III",
                "Summons a portal that goes to the destination of the caster's linked portal, set with Secondary Portal Tie.",
            )
        },
        // From here on, it's what Pathwarden Thorolf takes and gives, and what's in his
        // chest: see `chests`.
        Definition {
            scale: Some(0.67),
            value: 0,
            burden: 10,
            ..kept(
                "Turn this token into one of the Pathwarden Greeters at Holtburg, Yaraq, Shoushi, or Sanamar to receive a key to the Pathwarden Supply Chest.",
                Definition {
                    kind: ItemType::MISC.bits(),
                    behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
                    usable: Some(Usable::SOURCE_UNUSABLE.bits()),
                    clothing_id: Some(0x1000_02C2),
                    ..food(
                        PATHWARDEN_TOKEN,
                        "Pathwarden Token",
                        None,
                        0x6495,
                        0x0200_0A0E,
                    )
                },
            )
        },
        Definition {
            kind: ItemType::GEM.bits(),
            behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            value: 0,
            burden: 0,
            max_stack: 1,
            hooks: Some(on_walls_and_ground.bits()),
            spell: Some(3811),
            cooldown_id: Some(3),
            cooldown: Some(30.0),
            unlimited_use: Some(1),
            ..kept(
                "A gift from the late Antius Blackmoor and his Page in Arwic. This gem is eternal. You can use it as often as you like.",
                food(BLACKMOORS_FAVOR, "Blackmoor's Favor", None, 0x4D8D, 0x0200_0179),
            )
        },
        // All of this is from the captures, except for how it looks on the ground. That's from ACE
        // World, and fits.
        Definition {
            kind: ItemType::GEM.bits(),
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            value: 500,
            burden: 10,
            max_stack: 25,
            hooks: Some(HookType::WALL.bits()),
            spell: Some(157),
            spellcraft: Some(210),
            max_mana: Some(50),
            cooldown_id: Some(1000),
            cooldown: Some(15.0),
            portal: Some(8989),
            description: Some("Use this gem to summon a short-lived portal to Holtburg. This gem works best if used outside in a relatively flat area.".into()),
            ..colored(
                0x1000_010B,
                82,
                food(8976, "Holtburg Portal Gem", None, 0x2D29, 0x0200_0921),
            )
        },
        Definition {
            kind: ItemType::GEM.bits(),
            icon_overlay: Some(0x7412),
            alteration: Some(alterations::SPECIALIZE),
            altered_skill: Some(SkillId::Summoning as u32),
            ..raising_gem(
                49484,
                "Summoning Gem of Enlightenment",
                0x28FC,
                "Use this gem to specialize a trained skill. It will cost you four skill credits to specialize the Summoning skill.",
            )
        },
        // ACE World's text is another one.
        Definition {
            kind: ItemType::GEM.bits(),
            icon_overlay: Some(0x7412),
            alteration: Some(alterations::LOWER),
            altered_skill: Some(SkillId::Summoning as u32),
            ..lowering_gem(
                49481,
                "Summoning Gem of Forgetfulness",
                0x28FD,
                "Use this gem to lower a specialized skill to trained, or a trained skill to untrained. This gem will return four skill credits when used to unspecialize or eight skill credits when used to untrain the Summoning skill. ",
            )
        },
        // These two only make the third one, see `recipes`.
        part(
            ItemType::MISC,
            Definition {
                icon_overlay: Some(0x29AF),
                ..lowering_gem(
                    LOWERING_STRENGTH,
                    "Gem of Lowering Strength",
                    0x28FD,
                    "Combine this gem with an attribute raising gem to transfer up to 10 points of strength to another attribute. ",
                )
            },
        ),
        part(
            ItemType::MISC,
            Definition {
                icon_overlay: Some(0x29AA),
                ..raising_gem(
                    RAISING_COORDINATION,
                    "Gem of Raising Coordination",
                    0x28FC,
                    "Combine this gem with an attribute lowering gem to transfer up to 10 points of another attribute to your coordination. ",
                )
            },
        ),
        Definition {
            lowers_attribute: Some(AttributeId::Strength as u32),
            raises_attribute: Some(AttributeId::Coordination as u32),
            sellable: Some(0),
            ..lowering_gem(
                STRENGTH_TO_COORDINATION,
                "Strength To Coordination Gem",
                0x29A5,
                "Use this gem to transfer up to 10 points of your Strength into your Coordination. ",
            )
        },
        augmenting(
            29268,
            "Might of the Seventh Mule",
            BURDEN_LIMIT,
            1_000_000_000,
            "Using this gem will give you 20% more burden-carrying capacity for each gem used.  You can augment yourself five times in this way, but you will need a new gem for each augmentation.",
        ),
        augmenting(
            29271,
            "Enduring Enchantment",
            DEATH_SPELL_LOSS,
            4_000_000_000,
            "After using this gem, spells that were cast on you prior to death will remain in effect when you resurrect at your Lifestone. Spells will still expire on death if you are killed in a PK battle. Spells will remain if you are killed in PKLite. This augmentation cannot be repeated.",
        ),
        magic_gem(9426, "Armor Diamond", 0x13CD, 61, 2393, "A gem of armor."),
        magic_gem(9432, "Sharp Topaz", 0x13CE, 83, 2400, "A gem of slashing protection."),
        service(8180, "Evaporate All Magic Other", 1000, 1847),
        service(8181, "Extinguish All Magic Other", 2000, 1853),
        service(8182, "Cleanse All Magic Other", 3000, 1859),
        // Nobody is known to have sold it, so only the operator can give it. All but the color is from
        // the captures, where 36 examinations showed the text and the mana. That's from ACE World.
        Definition {
            scale: Some(1.2),
            value: 1000,
            max_stack: 25,
            max_mana: Some(250),
            mana: Some(150),
            short_description: None,
            description: Some(
                "A small glowing gem, that seems to radiate light from an internal source.".into(),
            ),
            ..magic_gem(9193, "Gem of Stillness", 0x1FAD, 2, 3180, "")
        },
        // The text is from ACE's world data (v0.9.296), as nobody examined one in the
        // captures.
        Definition {
            usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_REMOTE).bits()),
            target_kind: Some((ItemType::MISC | ItemType::CONTAINER).bits()),
            value: 0,
            burden: 10,
            max_uses: Some(1),
            unlocks: Some(PATHWARDEN_LOCK.into()),
            slots: None,
            ..kept(
                "This key unlocks the Pathwarden Supply chests that can be found in Holtburg, Yaraq, Shoushi, and Sanamar.",
                wearable(
                    PATHWARDEN_KEY,
                    "Pathwarden Supply Key",
                    ItemType::KEY,
                    EquipMask::empty(),
                    0x1419,
                    0x0200_0160,
                ),
            )
        },
        // These four are for the Holtburg part of the quest Regicide. They're as in ACE World, and in
        // the captures where those show it.
        Definition {
            behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::BOOK).bits(),
            value: 0,
            burden: 5,
            ..bound(
                stamps::NOTE_QUEST,
                "A note.",
                book(CRYPTIC_NOTE, "A Cryptic Note", 0x23D2, 0x0200_0BE2, 1),
            )
        },
        Definition {
            behavior: (ObjectDescriptionFlag::ATTACKABLE | ObjectDescriptionFlag::BOOK).bits(),
            value: 0,
            burden: 5,
            ..kept(
                "A letter from Sir Rylanan to Sir Tenshin, in Shoushi.",
                book(
                    LETTER_TO_TENSHIN,
                    "Sir Rylanan's Letter to Sir Tenshin",
                    0x23C3,
                    0x0200_0155,
                    2,
                ),
            )
        },
        Definition {
            clothing_id: Some(0x1000_0357),
            short_description: Some("A Glass Spherule.".into()),
            ..bound(
                stamps::SPHERULE_QUEST,
                "A Glass Spherule. A strange substance seems to be swirling inside it. You cannot divine its use.",
                Definition {
                    // Retail sent none of these. TODO: It glowed.
                    sounds: None,
                    effects: None,
                    ..trophy(GLASS_SPHERULE, "Glass Spherule", 0x23D0, 0x0200_0920, None, 0, 150)
                },
            )
        },
        Definition {
            usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_REMOTE).bits()),
            target_kind: Some((ItemType::MISC | ItemType::CONTAINER).bits()),
            max_uses: Some(1),
            unlocks: Some(STORAGE_LOCK.into()),
            clothing_id: Some(0x1000_035D),
            use_text: Some("Use this item on a locked door or chest to unlock it.".into()),
            kind: ItemType::KEY.bits(),
            ..trophy(STORAGE_KEY, "Storage Key", 0x23D5, 0x0200_0160, None, 50, 50)
        },
        // Strength Self II
        pathwarden_armor(
            33597,
            "Plate Hauberk",
            "1482 1328",
            EquipMask::CHEST | EquipMask::ABDOMEN | EquipMask::UPPER_ARMS | EquipMask::LOWER_ARMS,
            CoverageMask::CHEST
                | CoverageMask::ABDOMEN
                | CoverageMask::UPPER_ARMS
                | CoverageMask::LOWER_ARMS,
            2500,
            (0x12F6, 0x0200_00D4, 0x1000_00A5),
        ),
        // Endurance Self II
        pathwarden_armor(
            33601,
            "Plate Leggings",
            "1350 1482",
            EquipMask::UPPER_LEGS | EquipMask::LOWER_LEGS,
            CoverageMask::UPPER_LEGS | CoverageMask::LOWER_LEGS,
            2000,
            (0x0FDC, 0x0200_01A8, 0x1000_0016),
        ),
        // Quickness Self II
        pathwarden_armor(
            PATHWARDEN_SOLLERETS,
            "Sollerets",
            "1482 1398",
            EquipMask::FEET,
            CoverageMask::FEET,
            540,
            (0x0FAD, 0x0200_00DE, 0x1000_028B),
        ),
        // Coordination Self II
        pathwarden_armor(
            PATHWARDEN_GAUNTLETS,
            "Gauntlets",
            "1482 1374",
            EquipMask::HANDS,
            CoverageMask::HANDS,
            900,
            (0x0FCD, 0x0200_00D8, 0x1000_0011),
        ),
        // Focus Self II and Willpower Self II
        Definition {
            hooks: Some(HookType::WALL.bits()),
            ..pathwarden_armor(
                PATHWARDEN_HELM,
                "Helm",
                "1482 1422 1446",
                EquipMask::HEAD,
                CoverageMask::HEAD,
                600,
                (0x0FCF, 0x0200_00DA, 0x1000_002C),
            )
        },
        // How much mana it gives is from the captures.
        Definition {
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            max_mana: Some(1000),
            hooks: None,
            use_text: Some(GIVES_MANA.into()),
            ..mana_stone(4616, "Great Mana Charge", 0x32CC, 0x0200_04B9, 5500, 1.0, 1.0)
        },
        // Endurance, Impenetrability, Focus, Willpower and Strength Self II
        Definition {
            attuned: Some(AttunedStatus::Attuned as u8),
            bonded: Some(BondedStatus::Bonded as u8),
            value: 0,
            burden: 250,
            coverage: Some(
                (CoverageMask::HEAD
                    | CoverageMask::CHEST
                    | CoverageMask::ABDOMEN
                    | CoverageMask::UPPER_ARMS
                    | CoverageMask::LOWER_ARMS
                    | CoverageMask::UPPER_LEGS
                    | CoverageMask::LOWER_LEGS
                    | CoverageMask::FEET)
                    .bits(),
            ),
            ..casting(
                "1350 1482 1422 1446 1328",
                protecting(
                    50,
                    [1.0, 1.0, 1.0, 0.4, 0.4, 0.6, 0.4],
                    // ACE World says cloth, but it sounded like metal.
                    ArmorType::Metal,
                    clothing(
                        0x1000_018E,
                        4,
                        0.5,
                        wearable(
                            40439,
                            "Pathwarden Robe",
                            ItemType::CLOTHING,
                            EquipMask::HEAD
                                | EquipMask::CHEST
                                | EquipMask::ABDOMEN
                                | EquipMask::UPPER_ARMS
                                | EquipMask::LOWER_ARMS
                                | EquipMask::UPPER_LEGS
                                | EquipMask::LOWER_LEGS
                                | EquipMask::FEET,
                            0x1B92,
                            0x0200_01A6,
                        ),
                    ),
                ),
            )
        },
        Definition {
            // Augmented Understanding II
            spells: Some("5154".into()),
            spellcraft: Some(50),
            difficulty: Some(15),
            max_mana: Some(6000),
            mana_rate: Some(0.049),
            scale: Some(0.67),
            value: 50,
            burden: 60,
            description: Some("A gearwork compass, may it guide your way.".into()),
            ..wearable(
                41513,
                "Pathwarden Trinket",
                ItemType::JEWELRY,
                TRINKET_SLOT,
                0x6AA4,
                0x0200_0179,
            )
        },
        restoring(
            CurVitalId::CurrentStamina,
            10,
            Definition {
                kind: ItemType::CRAFT_COOKING_BASE.bits(),
                value: 20,
                burden: 460,
                use_text: Some("Use this item to eat it.".into()),
                ..food(CHICKEN, "Chicken", None, 0x1043, 0x0200_0177)
            },
        ),
        trophy(DRUDGE_CHARM, "Drudge Charm", 0x1A58, 0x0200_00FB, Some(0.37), 5, 40),
        // Nobody got one in the captures, so all of this is from ACE World.
        Definition {
            use_text: Some("This has no apparent use.".into()),
            ..part(
                ItemType::CRAFT_COOKING_BASE,
                colored(
                    0x1000_0178,
                    40,
                    trophy(TAN_RAT_TAIL, "Tan Rat Tail", 0x1A70, 0x0200_0181, Some(0.4), 2, 30),
                ),
            )
        },
        Definition {
            kind: ItemType::GEM.bits(),
            use_text: Some("Combine with another dark speck to make a dark sliver.".into()),
            description: Some("A jet-black, tiny bit of something hard and crystalline.".into()),
            hooks: Some(HookType::WALL.bits()),
            ..part(
                ItemType::GEM,
                colored(
                    0x1000_01FE,
                    39,
                    trophy(DARK_SPECK, "Dark Speck", 0x1CAE, 0x0200_07B6, Some(0.8), 0, 1),
                ),
            )
        },
        Definition {
            use_text: Some("Use this with other pyreal motes.".into()),
            description: Some("A mote of pyreal.".into()),
            hooks: Some(HookType::WALL.bits()),
            ..part(
                ItemType::MISC,
                colored(
                    0x1000_01FE,
                    21,
                    trophy(PYREAL_MOTE, "Pyreal Mote", 0x1C28, 0x0200_07B6, Some(0.8), 10, 1),
                ),
            )
        },
        colored(
            0x1000_0178,
            39,
            trophy(MUD_GOLEM_HEART, "Mud Golem Heart", 0x2160, 0x0200_0181, Some(0.4), 75, 100),
        ),
        // Sir Rylanan gives them. This is from ACE World.
        colored(
            0x1000_0178,
            4,
            Definition {
                clothing_id: Some(0x1000_0178),
                palette_template: Some(4),
                ..trophy(WOOD_HEART, "Wood Heart", 0x1A5C, 0x0200_0181, Some(0.4), 5, 150)
            },
        ),
        // The icons and values are from the captures.
        note(2621, 0x16CB, 100),
        note(2622, 0x16CD, 500),
        note(2623, 0x16CE, 1_000),
        note(2624, 0x16CC, 5_000),
        note(2625, 0x16C9, 10_000),
        note(2626, 0x16CA, 50_000),
        note(2627, 0x16CF, 100_000),
        note(20628, 0x275F, 150_000),
        note(20629, 0x2760, 200_000),
        note(TRADE_NOTE, 0x2761, 250_000),
        // As examined in the captures.
        Definition {
            kind: ItemType::GEM.bits(),
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            usable: Some((Usable::SOURCE_CONTAINED | Usable::TARGET_CONTAINED).bits()),
            target_kind: Some((ItemType::ARMOR | ItemType::CLOTHING | ItemType::GEM).bits()),
            max_stack: 100,
            sellable: Some(0),
            description: Some("A Tailoring Kit used on a piece of armor to take its appearance so it may be applied to another piece of armor. This process will destroy the initial target armor.".into()),
            ..trophy(ARMOR_TAILORING_KIT, "Armor Tailoring Kit", 0x6BCB, 0x0200_04DD, None, 1, 10)
        },
        // The look of some girth, whose name and look each has. In the captures, all that were made
        // of girths had the rest, whatever the girth was. This name is the one in ACE World.
        Definition {
            icon_overlay: Some(0x11F7),
            coverage: Some(CoverageMask::HANDS.bits()),
            ..part(
                ItemType::ARMOR | ItemType::CLOTHING,
                protecting(
                    0,
                    [1.3, 1.0, 1.0, 0.4, 0.4, 0.6, 0.4],
                    ArmorType::None,
                    Definition {
                        kind: ItemType::GEM.bits(),
                        ..trophy(GIRTH_APPEARANCE, "Yoroi Girth", 0x12F2, 0x0200_00D7, None, 653, 919)
                    },
                ),
            )
        },
        // The same in all captures: 68 messages about it, and 35 examinations. Only the class of the
        // pet is from ACE World.
        Definition {
            kind: ItemType::MISC.bits(),
            behavior: (ObjectDescriptionFlag::INSCRIBABLE | ObjectDescriptionFlag::ATTACKABLE)
                .bits(),
            target_kind: Some(ItemType::CREATURE.bits()),
            icon_overlay: Some(0x742D),
            icon_underlay: Some(0x7420),
            icon_effects: Some(IconHighlight::MAGICAL.bits()),
            scale: Some(0.4),
            value: 5,
            max_stack: 1,
            max_uses: Some(50),
            cooldown_id: Some(213),
            cooldown: Some(45.0),
            use_skill: Some(SkillId::Summoning as u32),
            use_skill_level: Some(50),
            pet: Some(MUD_GOLEM_PET),
            attuned: Some(AttunedStatus::Normal as u8),
            bonded: Some(BondedStatus::Bonded as u8),
            sellable: Some(1),
            use_text: Some("Use this essence to summon or dismiss your Mud Golem.".into()),
            ..colored(
                0x1000_0178,
                20,
                food(MUD_GOLEM_ESSENCE, "Mud Golem Essence", None, 0x741F, 0x0200_0181),
            )
        },
        // This is as in ACE World, and in the captures where those show it.
        // TODO: It was for the gamblers beside Monty.
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            max_stack: 100,
            bonded: Some(BondedStatus::Bonded as u8),
            sellable: Some(0),
            clothing_id: Some(0x1000_02C2),
            description: Some(
                "A gambling token accepted by all High-Stakes Gamemasters.".into(),
            ),
            ..trophy(GAMBLING_TOKEN, "High-Stakes Gambling Token", 0x1FF4, 0x0200_0A0E, Some(0.67), 10_000, 10)
        },
        seeds(LITTLE_GREEN_SEEDS),
        seeds(MORE_GREEN_SEEDS),
        Definition {
            behavior: ObjectDescriptionFlag::ATTACKABLE.bits(),
            target_kind: Some(
                (ItemType::FOOD | ItemType::MISC | ItemType::CRAFT_COOKING_BASE).bits(),
            ),
            value: 14,
            burden: 15,
            use_text: Some("This item is used in cooking.".into()),
            short_description: Some("A small stick of peppermint candy.".into()),
            hooks: Some((HookType::FLOOR | HookType::YARD).bits()),
            ..ingredient(PEPPERMINT_STICK, "Peppermint Stick", "Peppermint Sticks", 0x239F, 0x0200_0BC2)
        },
        Definition {
            icon_overlay: Some(0x2645),
            clothing_id: Some(0x1000_03C1),
            use_text: Some("Use Item Tinkering skill to stamp this symbol onto a flag. Dye this stamp first if you wish the symbol to be a color other than white. This item can be placed on wall hooks.".into()),
            short_description: Some("A stamp with the symbol of the Academy Guard.".into()),
            hooks: Some(HookType::WALL.bits()),
            ..part(
                ItemType::ARMOR | ItemType::CLOTHING,
                trophy(ACADEMY_STAMP, "Academy Stamp", 0x26DB, 0x0200_09BA, None, 100, 10),
            )
        },
    ];
    let mut all = first();
    all.extend(rest());
    for definition in &mut all {
        if DESTROYED_ON_SALE.contains(&definition.class) {
            definition.destroyed_on_sale = Some(1);
        }
    }
    all
}

/// The classes that have `DestroyOnSell` in ACE World. In the captures, vendors didn't offer 488 of
/// 490 such things that players had just sold them, but 2,837 of 2,884 others.
const DESTROYED_ON_SALE: [u32; 167] = [
    1549, 1550, 1552, 1554, 1555, 1556, 1559, 1564, 1565, 1569, 1573, 1577, 1578, 1584, 1585, 1588,
    1589, 1638, 1639, 1640, 1641, 1642, 1658, 1776, 1778, 1782, 1783, 1785, 1837, 1857, 1859, 1862,
    1872, 1874, 1879, 1880, 1885, 1887, 1891, 1894, 1895, 1896, 1898, 2135, 2621, 2622, 2623, 2624,
    2625, 2626, 2627, 2679, 2680, 2681, 2702, 2703, 2704, 2705, 2706, 2782, 2783, 2784, 2902, 2903,
    2904, 2905, 2906, 2927, 2930, 3669, 3672, 3673, 3725, 4133, 5027, 5492, 5998, 5999, 6000, 6001,
    6002, 6353, 8329, 8920, 9064, 9193, 9426, 9432, 11351, 11710, 12739, 12740, 12741, 12742,
    12743, 12744, 12745, 12746, 12747, 12748, 12749, 14424, 14436, 14439, 14445, 14838, 15268,
    15269, 15270, 15271, 20241, 20246, 20440, 20618, 20619, 20620, 20621, 20622, 20623, 20624,
    20628, 20629, 20630, 20854, 20990, 20993, 21302, 23735, 27234, 27236, 27237, 27260, 28002,
    29575, 33608, 33613, 33620, 33621, 37721, 37723, 37724, 37777, 37787, 40439, 43173, 43286,
    43294, 43302, 43310, 43318, 43320, 43329, 43338, 45533, 45534, 45537, 45538, 45541, 45542,
    45545, 45546, 45549, 45550, 45553, 45554, 45557, 45558,
];

/// The clothing IDs of all items and fixtures that have one, for what those look like.
pub fn clothing_ids() -> BTreeSet<u32> {
    let definitions = temporary().into_iter();
    let of_items = definitions.filter_map(|it| it.clothing_id);
    let fixtures = fixtures::temporary().into_iter();
    let of_fixtures = fixtures.map(|it| it.clothing_id).filter(|id| *id != 0);
    of_items.chain(of_fixtures).collect()
}

/// All columns, as the table has them.
fn columns() -> String {
    let columns = COLUMNS.map(|(name, column)| column.sql(name)).join(", ");
    format!("{columns}, temporary INTEGER NOT NULL DEFAULT 0 CHECK (temporary IN (0, 1))")
}

/// Selects `count`: how many tables of the world database have other columns. This has
/// to run before the schema, which couldn't add its rows to those.
pub fn count_old_tables(prefix: Option<&str>) -> String {
    let tables = table(prefix, "sqlite_master");
    let columns = columns().replace('\'', "''");
    format!(
        "SELECT COUNT(*) AS count FROM {tables} WHERE type = 'table' AND ((name = 'item_definitions' AND instr(sql, '{columns}') = 0) OR (name = 'npc_emotes' AND instr(sql, ' gift ') = 0) OR (name = 'npc_emotes' AND instr(sql, ' percent ') = 0) OR (name = 'npc_emotes' AND instr(sql, ' stat ') = 0) OR (name = 'npc_bodies' AND instr(sql, ' translucency ') = 0) OR (name = 'quest_definitions' AND instr(sql, ' max_solves ') = 0) OR (name = 'contract_definitions' AND instr(sql, ' progress ') = 0) OR (name = 'monster_quests' AND instr(sql, ' silent ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' falls_for ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' height ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' acid_armor ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' war_magic ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' idles_every ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' coordination ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' translucency ') = 0) OR (name = 'monster_definitions' AND instr(sql, ' treasure ') = 0) OR (name = 'treasure_types' AND instr(sql, ' magic_kinds ') = 0) OR (name = 'treasure_details' AND instr(sql, ' magic ') = 0) OR (name = 'treasure_weapons' AND instr(sql, ' mana_conversions ') = 0) OR (name = 'npc_vendors' AND instr(sql, ' currency ') = 0) OR (name = 'spells' AND instr(sql, ' loss ') = 0) OR (name = 'spells' AND instr(sql, ' scarab ') = 0) OR (name = 'spells' AND instr(sql, ' quick ') = 0) OR (name = 'spells' AND instr(sql, ' bolts ') = 0) OR (name = 'spells' AND instr(sql, ' spread ') = 0) OR (name = 'spells' AND instr(sql, ' ends_good ') = 0) OR (name = 'spells' AND instr(sql, 'effect BETWEEN 0 AND {LAST_EFFECT}') = 0) OR (name = 'portal_definitions' AND instr(sql, ' restrictions ') = 0) OR (name = 'portal_definitions' AND instr(sql, ' quest ') = 0) OR (name = 'recipes' AND instr(sql, ' failed_text ') = 0) OR (name = 'monster_drops' AND instr(sql, ' own_values ') = 0) OR (name = 'monster_drops' AND instr(sql, ' chance ') = 0) OR (name = 'fixture_definitions' AND instr(sql, 'kind BETWEEN 0 AND 12') = 0) OR (name = 'fixture_definitions' AND instr(sql, ' sounds ') = 0) OR (name = 'fixture_definitions' AND instr(sql, ' state ') = 0) OR (name = 'fixture_definitions' AND instr(sql, ' resistance ') = 0) OR (name = 'fixture_definitions' AND instr(sql, ' clothing_id ') = 0))"
    )
}

/// Refuse a database with such a table.
pub fn check_old_tables(count: u32) -> Result<(), StoreError> {
    if count == 0 {
        return Ok(());
    }
    Err(StoreError::new(
        "the world database is from another version: some of its tables have other columns. Delete that database to start with a new one. What characters have isn't in it",
    ))
}

/// Definitions by their class.
pub fn by_class(definitions: Vec<Definition>) -> HashMap<u32, Arc<Definition>> {
    let definitions = definitions.into_iter();
    definitions
        .map(|definition| (definition.class, Arc::new(definition)))
        .collect()
}

/// How many definitions one statement adds. They take about 550 bytes each, and D1 takes
/// 100,000 bytes.
const ITEMS_AT_ONCE: usize = 50;

/// As in `store::world_schema`, `prefix` is the alias of an attached SQLite
/// database, or `None` for D1.
///
/// This also adds the temporary definitions, and corrects those that are there
/// already. It leaves alone any with `temporary` = 0, which is what new rows
/// have, so real data can replace them. Running it again writes nothing.
///
/// Stores have to run it as one transaction: the definitions are in several statements, as
/// one for all of them would be too long for D1.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    schema_with(prefix, &temporary())
}

fn schema_with(prefix: Option<&str>, items: &[Definition]) -> String {
    let definitions = table(prefix, "item_definitions");
    let columns = columns();
    let names = column_names("");
    let changes = COLUMNS.map(|(name, _)| format!("{name} = excluded.{name}"));
    let changes = changes.join(", ");
    let new = column_names("excluded.");
    let inserts = items.chunks(ITEMS_AT_ONCE).map(|items| {
        let rows = items.iter().map(|item| format!("({}, 1)", item.values()));
        let rows = rows.collect::<Vec<_>>().join(", ");
        format!(
            " INSERT INTO {definitions} ({names}, temporary) VALUES {rows} ON CONFLICT (class) DO UPDATE SET {changes} WHERE temporary = 1 AND ({names}) IS NOT ({new});"
        )
    });
    let inserts: String = inserts.collect();
    format!("CREATE TABLE IF NOT EXISTS {definitions} ({columns});{inserts}")
}

/// The SQL for a JSON object with these fields, each like `'name', name`. It leaves out some of
/// those that are NULL, so whatever reads it has to treat a missing one the same.
pub(crate) fn json_object(fields: &[String]) -> String {
    // A function can have 127 arguments at most on D1.
    let mut parts = fields
        .chunks(60)
        .map(|fields| format!("json_object({})", fields.join(", ")));
    let first = parts.next().unwrap_or_default();
    parts.fold(first, |all, part| format!("json_patch({all}, {part})"))
}

/// Selects `definition`: a `Definition` as JSON.
fn select(prefix: Option<&str>) -> String {
    let definitions = table(prefix, "item_definitions");
    let fields = COLUMNS.map(|(name, _)| format!("'{name}', {name}"));
    let mut fields = fields.to_vec();
    let quests = table(prefix, "quest_definitions");
    fields.push(format!(
        "'quest_wait', (SELECT min_delta FROM {quests} q WHERE q.name = quest)"
    ));
    let all = json_object(&fields);
    format!("SELECT {all} AS definition FROM {definitions}")
}

/// Parameter: classes, as a JSON array.
pub fn list(prefix: Option<&str>) -> String {
    let select = select(prefix);
    format!("{select} WHERE class IN (SELECT value FROM json_each(?1))")
}

/// Parameter: a name, in any case, or a class as text. If there are several, the lowest
/// class counts.
pub fn find(prefix: Option<&str>) -> String {
    let select = select(prefix);
    format!(
        "{select} WHERE name = ?1 COLLATE NOCASE OR CAST(class AS TEXT) = ?1 ORDER BY class LIMIT 1"
    )
}

/// Parameter: how many. Selects `name`.
pub fn names(prefix: Option<&str>) -> String {
    let definitions = table(prefix, "item_definitions");
    format!("SELECT name FROM {definitions} ORDER BY class LIMIT ?1")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests and tokio's workers have 2 MB for everything, and most of the items' share
    /// grows with each one that's added.
    #[test]
    fn all_items_need_little_of_the_stack() {
        let thread = std::thread::Builder::new().stack_size(400 * 1024);
        let count = thread.spawn(|| temporary().len()).unwrap();
        assert!(count.join().unwrap() > 100);
    }

    /// As the worker's README says, no other bit can be set.
    #[test]
    fn a_service_is_nothing_else() {
        let is_service = |kind: ItemType| {
            let service = temporary().into_iter().find(|it| it.class == 8180);
            let mut service = service.unwrap();
            service.kind = kind.bits();
            (service.is_service(), service.teaches())
        };
        assert_eq!(is_service(ItemType::SERVICE), (true, None));
        let both = is_service(ItemType::SERVICE | ItemType::GEM);
        assert_eq!(both, (false, None));
    }

    #[test]
    fn only_some_weapons_can_be_used() {
        let find = |class| temporary().into_iter().find(|it| it.class == class);
        let axe = find(5027).unwrap();
        let expected = Weapon {
            damage: Damage {
                most: 13.0,
                variance: 0.5,
            },
            kind: DamageType::SLASHING,
            attacks: 4, // Slash
            skill: 45,  // Light Weapons
            time: 60,
            targets: 1,
        };
        assert_eq!(axe.weapon(), Some(expected));
        let dagger = find(314).unwrap();
        assert!(dagger.weapon().is_some());
        assert_eq!(dagger.weapon(), dagger.any_weapon());
        assert_eq!(dagger.weapon().unwrap().attacks, 160); // DoubleSlash, DoubleThrust
        let changes: [fn(&mut Definition); 8] = [
            |it| it.attack_type = None,
            |it| it.attack_type = Some(0x40), // TripleSlash
            |it| it.attack_type = Some(0xA6), // Once or twice
            |it| it.damage = None,
            |it| it.damage_type = Some((DamageType::SLASHING | DamageType::FIRE).bits()),
            |it| it.weapon_skill = Some(5), // Mace, which isn't a skill anymore
            |it| it.weapon_time = None,
            |it| it.slots = Some(EquipMask::SHIELD.bits()),
        ];
        for change in changes {
            let mut other = axe.clone();
            change(&mut other);
            assert_eq!(other.weapon(), None);
        }
        let spadone = find(TRAINING_SPADONE).unwrap();
        assert_eq!(spadone.weapon().unwrap().targets, 2);
        let changes: [fn(&mut Definition); 3] = [
            |it| it.weapon_skill = Some(45), // Light Weapons
            |it| it.slots = Some(EquipMask::MELEE_WEAPON.bits()),
            |it| it.attack_type = Some(2), // Thrust
        ];
        for change in changes {
            let mut other = spadone.clone();
            change(&mut other);
            assert_eq!(other.weapon(), None);
        }
    }

    #[test]
    fn no_statement_gets_longer_with_more_items() {
        let items = temporary();
        let longest = |items: &[Definition]| {
            let schema = schema_with(None, items);
            schema.split_inclusive("; ").map(str::len).max().unwrap()
        };
        let many = [items.clone(), items.clone(), items.clone()].concat();
        // Half of what D1 takes: see `schema` in gromnie-server-worker.
        for items in [&items[..], &many] {
            let length = longest(items);
            assert!(length < 50_000, "{length} bytes for {} items", items.len());
        }
    }

    #[test]
    fn plurals_are_as_in_retail() {
        let definitions = temporary().into_iter();
        let mut shoes = definitions.clone().find(|kind| kind.name == "Shoes");
        let shoes = shoes.as_mut().unwrap();
        assert_eq!(shoes.plural(), "Shoess");
        shoes.name = "The Story of the Lost Sisters".into();
        assert_eq!(shoes.plural(), "The Story of the Lost Sisterss");
        let bread = definitions.into_iter().find(|kind| kind.name == "Bread");
        assert_eq!(bread.unwrap().plural(), "Loaves of Bread");
    }
}
