//! What items there are, and what characters carry.
//!
//! A definition describes a kind of item, such as an apple. The store has the
//! items themselves, one row each, so an item can only be in one place.
//!
//! New characters start with a few. Apart from that, nothing that a client sends
//! can create an item out of nothing: a `Move` only puts what's already there
//! somewhere else, such as on the ground, and a `Deal` with a vendor needs something
//! of at least the same value for it. What someone crafts can be worth more than what
//! they used, and is what the recipe in the world database says. The world itself
//! puts items on the ground: see `placements`. Only the operator can do more, outside
//! of the game.

pub mod books;
pub mod deals;
pub mod definitions;
pub mod enchanted;
pub mod inscriptions;
pub(crate) mod losses;
pub(crate) mod mana;
pub mod moves;
pub mod own;
pub mod placements;
pub(crate) mod requirements;
pub(crate) mod starting;
pub(crate) mod stock;
pub mod store;

use std::collections::HashMap;
use std::sync::Arc;

use asheron_rs::enums::{
    DamageType, EquipMask, IconHighlight, ItemType, MaterialType, ParentLocation, Placement,
};
pub use definitions::Definition;
pub(crate) use definitions::Weapon;
use enchanted::Enchanted;
pub(crate) use mana::Mana;
pub use moves::Move;
pub use own::Own;
use own::Values;

use crate::bows::Launcher;
use crate::cloaks::Cloak;
use crate::combat::{USUAL_BLOW, crippling_blow};
use crate::enchantments::WeaponAura;
use crate::experience::CharacterStats;
pub use crate::movement::Position;
use crate::salvage;
use crate::skills;

/// The IDs that items can have, which is ACE's range for everything that isn't
/// a player or part of the landscape (`ObjectGuid.cs`, `DynamicMin` and
/// `DynamicMax`), without those of bolts at the end: see `world::flights`. An ID is never
/// used again, not even after the item is gone.
pub const FIRST_ITEM_ID: u32 = 0x8000_0000;
pub const LAST_ITEM_ID: u32 = 0xEFFF_FFFF;

/// Whether an item can have this ID, so that it's worth looking for.
pub(crate) fn is_item_id(id: u32) -> bool {
    (FIRST_ITEM_ID..=LAST_ITEM_ID).contains(&id)
}

/// How many items fit in a character's main pack, besides packs. The client is
/// told this about every player.
pub const MAX_PACK_ITEMS: u8 = 102;

/// How many packs fit in it. The client is told this too.
pub const MAX_SIDE_PACKS: u8 = 7;

/// As an item's owner: it lies on the ground. No character has this ID, nor 0,
/// which is nobody.
pub(crate) const GROUND: u32 = 1;

/// As an item's container: it lies on the ground. That can't be the ID of an
/// item.
pub(crate) const ON_GROUND: u32 = u32::MAX;

/// As an item's container: its owner wears it, or has it in their hand. Its place
/// is the `EquipMask` of the slots that it's in. This can't be the ID of an item
/// either.
pub(crate) const WORN: u32 = 2;

/// As an item's container, while a move is planned: it's in something that isn't the
/// character's, such as a corpse. In the store, such an item has the ID of that as its
/// owner, and is in its main pack. What's in a pack there has the ID of the pack here too.
pub(crate) const ELSEWHERE: u32 = 3;

/// The slot of weapons for two hands, in the captures and in ACE (`EquipMask.TwoHanded`).
/// asheron-rs has no name for it.
pub(crate) const BOTH_HANDS: EquipMask = EquipMask::from_bits_retain(0x0200_0000);

/// Where a character holds what's in these slots, and how. `None` if it's worn,
/// so that it only changes the character's looks, or if it's ammunition: see `NOCKED`.
/// This is what retail servers sent. See `Item::hand` for the missile weapons that are held
/// differently.
pub(crate) fn hand(slots: EquipMask) -> Option<(ParentLocation, Placement)> {
    match slots {
        EquipMask::MELEE_WEAPON | BOTH_HANDS | EquipMask::WAND => {
            Some((ParentLocation::RightHand, Placement::RightHandCombat))
        }
        EquipMask::MISSILE_WEAPON => Some((ParentLocation::LeftHand, Placement::LeftHand)),
        EquipMask::SHIELD => Some((ParentLocation::Shield, Placement::Shield)),
        _ => None,
    }
}

/// Where a character holds a second weapon, which is in the slot for shields.
const LEFT_WEAPON: (ParentLocation, Placement) =
    (ParentLocation::LeftWeapon, Placement::RightHandCombat);

/// Whether it's a weapon that takes one hand. Either will do.
pub(crate) fn is_for_one_hand(definition: &Definition) -> bool {
    definition.slots == Some(EquipMask::MELEE_WEAPON.bits())
}

/// Where an archer holds the next arrow while they're ready to shoot it.
pub(crate) const NOCKED: (ParentLocation, Placement) =
    (ParentLocation::RightHand, Placement::RightHandCombat);

/// Whether someone can't hold both what's in these slots and what's in the others.
fn needs_same_hand(slots: EquipMask, others: EquipMask) -> bool {
    let (Some(one), Some(other)) = (hand(slots), hand(others)) else {
        return false;
    };
    // It also takes both hands to shoot.
    let needs_both = |slots| [EquipMask::MISSILE_WEAPON, BOTH_HANDS].contains(&slots);
    one == other || needs_both(slots) || needs_both(others)
}

/// An item to create, by its class.
#[derive(Clone, Debug, PartialEq)]
pub struct NewItem {
    pub class: u32,
    pub amount: u16,
    /// `Stack::own`
    pub own: Option<Own>,
    /// The slots that a new character wears it in. It's in the main pack without this, and
    /// always for everyone else.
    pub worn_in: Option<EquipMask>,
}

impl NewItem {
    /// As its definition says.
    pub const fn new(class: u32, amount: u16) -> Self {
        Self {
            class,
            amount,
            own: None,
            worn_in: None,
        }
    }
}

/// The class of the token that Pathwarden Thorolf takes, and of the key that he gives.
pub(crate) const PATHWARDEN_TOKEN: u32 = 33613;
pub(crate) const PATHWARDEN_KEY: u32 = 33608;
/// What Aun Akuarea gives.
pub(crate) const MUDSLINGER_TOKEN: u32 = 27273;
pub(crate) const TASTY_PUDDING: u32 = 27260;
/// What Pathwarden Thorolf takes back.
pub(crate) const PATHWARDEN_SOLLERETS: u32 = 33605;
pub(crate) const PATHWARDEN_GAUNTLETS: u32 = 33606;
pub(crate) const PATHWARDEN_HELM: u32 = 33607;
/// What the Holtburg part of the quest Regicide is about: see `npc_emotes::rylanan`.
pub(crate) const CRYPTIC_NOTE: u32 = 14445;
pub(crate) const STORAGE_KEY: u32 = 14436;
pub(crate) const GLASS_SPHERULE: u32 = 14424;
pub(crate) const LETTER_TO_TENSHIN: u32 = 14439;
pub(crate) const WOOD_HEART: u32 = 3673;
/// What Monty the Munificent takes and sells: see `npc_emotes::monty`.
pub(crate) const TRADE_NOTE: u32 = 20630;
pub(crate) const GAMBLING_TOKEN: u32 = 44717;

/// An item, or a stack of the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Stack {
    /// With what's in `own`, so it's right for this item, and maybe not for others of its
    /// class.
    pub(crate) definition: Arc<Definition>,
    pub(crate) amount: u16,
    /// How often it can still be used. `None` if that's as often as a new one, or if
    /// it isn't that kind of item.
    pub(crate) uses: Option<u16>,
    /// What makes it different from others of its class. Stacks don't have this.
    pub(crate) own: Option<Own>,
}

/// A number as retail wrote it: "1,500".
pub fn grouped(number: u64) -> String {
    match (number / 1000, number % 1000) {
        (0, rest) => rest.to_string(),
        (thousands, rest) => format!("{},{rest:03}", grouped(thousands)),
    }
}

impl Stack {
    /// A new one. `None` if that many don't fit in a stack.
    pub fn new(definition: Definition, amount: u32) -> Option<Self> {
        let amount = u16::try_from(amount).ok()?;
        (1..=definition.max_stack).contains(&amount).then(|| Self {
            definition: Arc::new(definition),
            amount,
            uses: None,
            own: None,
        })
    }

    pub fn class(&self) -> u32 {
        self.definition.class
    }

    pub fn amount(&self) -> u16 {
        self.amount
    }

    /// With the material, as the client writes it: "Reed Shark Hide Coat".
    pub(crate) fn full_name(&self) -> String {
        let name = &self.definition.name;
        let Some(material) = self.own.as_ref().and_then(Own::material) else {
            return name.clone();
        };
        // The number is that of retail, but it wrote this one in another way.
        if material == MaterialType::SmokeyQuartz {
            return format!("Smoky Quartz {name}");
        }
        let mut full = String::new();
        for letter in format!("{material:?}").chars() {
            if letter.is_uppercase() && !full.is_empty() {
                full.push(' ');
            }
            full.push(letter);
        }
        format!("{full} {name}")
    }

    /// As in "You give Bo 1,500 Pyreals." In the captures, everything with a material had that
    /// in its name there. No stacks have one.
    pub(crate) fn label(&self) -> String {
        if self.amount == 1 {
            return self.full_name();
        }
        let amount = grouped(self.amount.into());
        format!("{amount} {}", self.definition.plural())
    }

    /// How often it can still be used, and how often a new one can, if it's used up bit
    /// by bit.
    pub fn uses(&self) -> Option<(u16, u16)> {
        let max = self.definition.max_uses?;
        Some((self.uses.unwrap_or(max), max))
    }

    /// `None` if it makes no sense, or if there's more of it than a client can be told.
    /// More than `max_stack` are fine: definitions can change, and nobody may lose an item
    /// because of that.
    pub fn with_own(
        definition: &Arc<Definition>,
        amount: u32,
        uses: Option<u16>,
        own: Option<Own>,
    ) -> Option<Self> {
        let definition = match &own {
            Some(own) => Arc::new(own.apply(definition, uses)?),
            None => definition.clone(),
        };
        Some(Self {
            definition,
            amount: u16::try_from(amount).ok()?,
            uses,
            own,
        })
    }

    /// The same for all that went into it, if it's a bag of salvage.
    pub(crate) fn workmanship(&self) -> Option<u32> {
        self.own.as_ref()?.values().workmanship
    }

    /// What it multiplies the Melee Defense of whoever fights with it by.
    pub(crate) fn melee_defense(&self) -> f64 {
        let own = self.own.as_ref();
        let own = own.and_then(|own| own.values().melee_defense);
        let percent = [self.definition.melee_defense, own];
        let percent = percent.into_iter().flatten().map(f64::from).sum::<f64>();
        (100.0 + percent) / 100.0
    }

    /// What a critical hit adds with it, as in `combat::USUAL_BLOW`, if whoever attacks is this
    /// good at things. `skill` is that of the weapon, or of the spell's school for a wand.
    pub(crate) fn blow(&self, stats: &CharacterStats, skill: u32) -> f32 {
        let own = self.own.as_ref().filter(|own| own.has_crippling_blow());
        let Some(skill) = own.and_then(|_| skills::info(skill)) else {
            return USUAL_BLOW;
        };
        // Everyone can fight with a weapon, but only the trained can cast without a wand's help.
        let level = match self.definition.kind == ItemType::CASTER.bits() {
            true => stats.base_skill_level(skill).unwrap_or_default(),
            false => stats.base_untrained_level(skill),
        };
        crippling_blow(level, self.definition.kind == ItemType::MELEE_WEAPON.bits())
    }

    /// What it multiplies the skill by that they attack with.
    pub(crate) fn attack(&self) -> f64 {
        let own = self.own.as_ref().and_then(|own| own.values().attack);
        (100.0 + f64::from(own.unwrap_or_default())) / 100.0
    }

    /// What it multiplies the Mana Conversion of whoever holds it by, with their spells on it.
    pub(crate) fn mana_conversion(&self, aura: &WeaponAura) -> f64 {
        let bonus = self.definition.mana_conversion.unwrap_or(0.0);
        1.0 + f64::from(bonus) * f64::from(aura.mana_conversion)
    }

    /// What it multiplies the damage of war spells of this kind by, if whoever casts them holds
    /// it. Against players, it's less: see `world::flights`. As in ACE
    /// (`GetCasterElementalDamageModifier` in `WorldObject_Weapon.cs`), spells on the holder only
    /// add to that for the wand's own kind.
    pub(crate) fn spell_damage(&self, kind: DamageType, aura: &WeaponAura) -> f32 {
        if self.definition.damage_type != Some(kind.bits()) {
            return 1.0;
        }
        (self.definition.spell_damage.unwrap_or(1.0) + aura.spell_damage).max(0.0)
    }

    /// What players see, which is the average in a bag of salvage.
    pub(crate) fn average_workmanship(&self) -> Option<f32> {
        let average = salvage::average(self.own.as_ref()?.values());
        let average = average.map(|it| it as f32);
        average.or_else(|| self.workmanship().map(|it| it as f32))
    }

    fn is_mana_stone(&self) -> bool {
        self.definition.kind & ItemType::MANA_STONE.bits() != 0
    }

    /// How much mana it gives to other items: what a mana stone got from one, or all that a mana
    /// charge has. 0 for an empty stone, and `None` for anything else.
    pub(crate) fn charge(&self) -> Option<u32> {
        let own = self.own.as_ref().and_then(|own| own.values().mana);
        let charge = own.or(self.definition.max_mana).unwrap_or(0);
        self.is_mana_stone().then_some(charge)
    }

    /// The same mana stone with this much mana to give. `None` if it isn't one.
    pub(crate) fn with_charge(&self, mana: u32) -> Option<Self> {
        self.charge()?;
        let own = self.own.as_ref().map(|own| own.values().clone());
        // Without a number, a mana charge is as full as a new one.
        let new = self.definition.max_mana.unwrap_or(0);
        self.with_values(Values {
            mana: (mana != new).then_some(mana),
            ..own.unwrap_or_default()
        })
    }

    /// How much mana a mana stone gets out of an item that has this much. `None` if it isn't one,
    /// or has no `efficiency`: then nothing happens to the item.
    ///
    /// It's rounded down: that fits 733 of the 735 times in the captures where it's known how much the
    /// item had. The other two were examined some time before. ACE rounds to the nearest number, which
    /// doesn't fit 88 of them.
    pub(crate) fn takes(&self, mana: u32) -> Option<u32> {
        let efficiency = self
            .definition
            .efficiency
            .filter(|_| self.is_mana_stone())?;
        // A float can be a bit less than the number that it stands for: 100 * 0.29 is less than 29.
        let exact = f64::from(mana) * efficiency * (1.0 + 2.0 * f64::EPSILON);
        Some(exact as u32)
    }

    /// `IconHighlight`: the glow around the icon. That of a mana stone tells the client that it's
    /// full. Otherwise, it asks the player whether to destroy the item that they use it on.
    pub(crate) fn icon_effects(&self) -> Option<u32> {
        let glow = IconHighlight::MAGICAL.bits();
        let effects = self.definition.icon_effects;
        match self.charge() {
            None => effects,
            Some(0) => effects.map(|it| it & !glow).filter(|it| *it != 0),
            Some(_) => Some(effects.unwrap_or(0) | glow),
        }
    }

    /// How to use it.
    pub(crate) fn use_text(&self) -> Option<String> {
        match self.charge() {
            Some(0) => Some(definitions::DRAINS_MANA.into()),
            Some(_) => Some(definitions::GIVES_MANA.into()),
            _ => self.definition.use_text.clone(),
        }
    }

    /// How much mana it has left for its spells, and how much a new one has. `None` if
    /// it doesn't have any.
    pub(crate) fn mana(&self) -> Option<(u32, u32)> {
        if self.is_mana_stone() {
            return None;
        }
        let max = self.definition.max_mana?;
        let left = self.own.as_ref().and_then(|own| own.values().mana);
        let left = left.or(self.definition.mana);
        Some((left.unwrap_or(max).min(max), max))
    }

    /// Its mana as its spells use it up. `None` if they don't work now.
    pub(crate) fn mana_in_use(&self) -> Option<Mana> {
        let since = self.own.as_ref()?.values().since?;
        let (left, _) = self.mana()?;
        let rate = self.definition.mana_rate.unwrap_or(0.0);
        Some(Mana::new(left, since, rate))
    }

    /// The same item with this much mana, which its spells use up if it's known since when.
    /// `None` if it can't have any.
    pub(crate) fn with_mana(&self, mana: u32, since: Option<u32>) -> Option<Self> {
        self.mana()?;
        let own = self.own.as_ref().map(|own| own.values().clone());
        let own = Own::new(Values {
            mana: Some(mana),
            since,
            ..own.unwrap_or_default()
        })?;
        Self::with_own(&self.definition, self.amount.into(), self.uses, Some(own))
    }

    /// The spells that someone cast on it.
    pub(crate) fn enchanted(&self) -> Option<&Enchanted> {
        self.own.as_ref()?.values().spells.as_ref()
    }

    /// The same item with these spells that someone cast on it. `None` if such items can be in
    /// stacks.
    pub(crate) fn with_enchanted(&self, spells: Option<Enchanted>) -> Option<Self> {
        let own = self.own.as_ref().map(|own| own.values().clone());
        self.with_values(Values {
            spells,
            ..own.unwrap_or_default()
        })
    }

    /// The same item with these values instead of its own.
    fn with_values(&self, values: Values) -> Option<Self> {
        let own = match values == Values::default() {
            true => None,
            false => Some(Own::new(values)?),
        };
        Self::with_own(&self.definition, self.amount.into(), self.uses, own)
    }

    /// Change the spells that someone cast on it, if there are any.
    fn change_enchanted(&mut self, change: impl FnOnce(Enchanted) -> Option<Enchanted>) {
        let changed = self.enchanted().map(|it| change(it.clone()));
        if let Some(changed) = changed.and_then(|spells| self.with_enchanted(spells)) {
            *self = changed;
        }
    }

    /// The same item with this much more mana. If it had none left, its spells only work again
    /// once someone puts it on. `None` if it can't have any.
    pub(crate) fn filled(&self, more: u32) -> Option<Self> {
        let (left, max) = self.mana()?;
        let since = self.own.as_ref().and_then(|own| own.values().since);
        let since = since.filter(|_| left > 0);
        self.with_mana(left.saturating_add(more).min(max), since)
    }

    /// The same item with this much less mana. `None` if it doesn't have that much.
    pub(crate) fn drained(&self, less: u32) -> Option<Self> {
        let (left, _) = self.mana()?;
        let since = self.own.as_ref().and_then(|own| own.values().since);
        self.with_mana(left.checked_sub(less)?, since)
    }

    /// The same item with the mana that it still has when its owner has been played for `age`
    /// seconds.
    pub(crate) fn counted(&self, age: u32) -> Option<Self> {
        let (left, since) = self.mana_in_use()?.at(age).points_and_since();
        self.with_mana(left, Some(since))
    }

    /// The same cloak as someone puts it on who has earned this much so far, as
    /// `CharacterStats::item_experience`. `None` if it isn't one.
    pub(crate) fn begin_to_grow(&self, earned: u64) -> Option<Self> {
        let cloak = Cloak::of(self)?;
        self.with_experience(cloak.experience, earned)
    }

    /// The same cloak with the experience that it has once its wearer has earned this much. `None`
    /// if nobody wears it.
    pub(crate) fn grown(&self, earned: u64) -> Option<Self> {
        let cloak = Cloak::of(self)?;
        let since = self.own.as_ref()?.values().since_experience?;
        self.with_experience(cloak.after(earned.saturating_sub(since)), earned)
    }

    fn with_experience(&self, experience: u64, since: u64) -> Option<Self> {
        let own = self.own.as_ref().map(|own| own.values().clone());
        self.with_values(Values {
            item_experience: Some(experience),
            since_experience: Some(since),
            ..own.unwrap_or_default()
        })
    }

    /// Whether this is still what `before` was, apart from the mana that its spells used, the
    /// experience that it gained, and the spells that someone cast on it.
    pub(crate) fn is_still(&self, before: &Self) -> bool {
        let without = |stack: &Self| stack.with_enchanted(None);
        let (Some(now), Some(before)) = (without(self), without(before)) else {
            return false;
        };
        now.is_as(&before)
    }

    fn is_as(&self, before: &Self) -> bool {
        let since = self.mana_in_use().map(|mana| mana.points_and_since().1);
        let counted = since.and_then(|since| before.counted(since));
        let own = self.own.as_ref().map(Own::values);
        let earned = own.and_then(|own| own.since_experience);
        let counted = counted.or_else(|| before.grown(earned?));
        self == counted.as_ref().unwrap_or(before)
    }

    /// How many items were salvaged for it, if it's a bag of salvage.
    pub(crate) fn salvaged_items(&self) -> Option<u32> {
        self.own.as_ref()?.values().items
    }

    /// What makes it different from others of its class, as it's stored: see `own`.
    pub fn own_text(&self) -> Option<Arc<str>> {
        self.own.as_ref().map(|own| own.text().clone())
    }

    /// What one of them is worth.
    ///
    /// Healing kits in the captures lost value with each use, in proportion: that's so
    /// for all but 7 of 316 used ones. A Handy Healing Kit, worth 10, still had 9 after
    /// one of its 20 uses. The value of a bag of salvage is what went into it. Essences
    /// kept theirs, whatever was left of their charges: 3,258 of 3,258 used ones of 540
    /// essences.
    pub(crate) fn unit_value(&self) -> u32 {
        let value = self.definition.value;
        let used = self.uses().filter(|(left, max)| left < max);
        let is_worth_less = self.salvaged_items().is_none() && self.definition.pet.is_none();
        let Some((left, max)) = used.filter(|_| is_worth_less) else {
            return value;
        };
        // It's less than `value`.
        (u64::from(value) * u64::from(left) / u64::from(max)) as u32
    }

    pub(crate) fn value(&self) -> u32 {
        self.unit_value().saturating_mul(self.amount.into())
    }

    /// Without what's in it, if it's a pack.
    pub(crate) fn burden(&self) -> u32 {
        self.definition.burden.saturating_mul(self.amount.into())
    }

    /// `Definition::takes_pack_slot`
    pub fn takes_pack_slot(&self) -> bool {
        self.definition.takes_pack_slot()
    }

    /// How many items fit in it, if it's a pack.
    pub fn capacity(&self) -> Option<u8> {
        self.definition.items_capacity
    }
}

/// An item that a character has.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: u32,
    pub stack: Stack,
    pub(crate) container: u32,
    pub(crate) place: u32,
}

impl Item {
    /// The slots that it's worn or held in, if it is.
    pub(crate) fn worn_in(&self) -> Option<EquipMask> {
        (self.container == WORN).then(|| EquipMask::from_bits_retain(self.place))
    }

    /// Where a character holds it, and how. `None` if it isn't in a hand, as for `hand`.
    pub(crate) fn hand(&self) -> Option<(ParentLocation, Placement)> {
        if self.is_second_weapon() {
            return Some(LEFT_WEAPON);
        }
        match Launcher::of(&self.stack.definition) {
            // An atlatl and its darts are both in the right hand in the captures, and so are
            // things to throw.
            Some(Launcher::Atlatl | Launcher::Thrown)
                if self.worn_in() == Some(EquipMask::MISSILE_WEAPON) =>
            {
                Some(NOCKED)
            }
            _ => hand(self.worn_in()?),
        }
    }

    /// Whether it's a weapon in the left hand.
    pub(crate) fn is_second_weapon(&self) -> bool {
        self.worn_in() == Some(EquipMask::SHIELD) && is_for_one_hand(&self.stack.definition)
    }

    /// Whether the character who plans a move with it has it. Otherwise, it's on the
    /// ground, or in something that isn't theirs. This doesn't know about packs there: see
    /// `carried`.
    pub(crate) fn is_carried(&self) -> bool {
        ![ON_GROUND, ELSEWHERE].contains(&self.container)
    }

    /// The same, but only if they neither wear nor hold it.
    pub(crate) fn is_in_pack(&self) -> bool {
        self.is_carried() && self.worn_in().is_none()
    }
}

/// Those that the character has, out of `items`: not what's on the ground, or in something
/// that isn't theirs, or in a pack in that.
pub(crate) fn carried(items: &[Item]) -> Vec<Item> {
    let carried = items
        .iter()
        .filter(|item| item.is_carried() && !is_elsewhere(items, item.container));
    carried.cloned().collect()
}

/// Whether what's in this container is `ELSEWHERE`, as the container is that or a pack that's
/// there.
fn is_elsewhere(items: &[Item], container: u32) -> bool {
    let is_there = |item: &Item| item.id == container && item.container == ELSEWHERE;
    container == ELSEWHERE || items.iter().any(is_there)
}

/// An item as it's stored. There may be no definition of it.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemRecord {
    pub id: u32,
    pub class: u32,
    pub amount: u32,
    /// The pack that it's in, or 0 for the main one, or `ON_GROUND` or `WORN`.
    pub container: u32,
    /// Items in a pack are in the order of these, and then of their IDs.
    pub place: u32,
    /// `Stack::uses`
    pub uses: Option<u16>,
    /// `Own`, as it's stored.
    pub own: Option<Arc<str>>,
}

impl ItemRecord {
    /// `None` if there's no definition of it, and as with `Stack::with_own`.
    pub(crate) fn item(&self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<Item> {
        let definition = definitions.get(&self.class)?;
        let own = match &self.own {
            Some(text) => Some(Own::parse(text)?),
            None => None,
        };
        Some(Item {
            id: self.id,
            stack: Stack::with_own(definition, self.amount, self.uses, own)?,
            container: self.container,
            place: self.place,
        })
    }
}

/// An item on the ground, as it's stored.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct GroundRow {
    pub id: u32,
    pub class: u32,
    pub amount: u32,
    /// From `Position::to_text`.
    pub location: String,
    /// `Spot::since`
    pub dropped_at: f64,
    /// `Stack::uses`
    pub uses: Option<u16>,
    /// `Own`, as it's stored.
    #[serde(rename = "own_values")]
    pub own: Option<String>,
}

/// Where an item lies on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub position: Position,
    /// When it was dropped, in seconds since 1970. If someone changes how many there are,
    /// it still disappears when it would have. So this is another time if as many as there
    /// are now would stay for longer or less long.
    pub since: f64,
}

impl GroundRow {
    /// `None` if it makes no sense, as with `ItemRecord::item`.
    pub fn item(&self, definitions: &HashMap<u32, Arc<Definition>>) -> Option<(Item, Spot)> {
        let record = ItemRecord {
            id: self.id,
            class: self.class,
            amount: self.amount,
            container: ON_GROUND,
            place: 0,
            uses: self.uses,
            own: self.own.as_deref().map(Into::into),
        };
        let position = Position::from_text(&self.location)?;
        let spot = Spot {
            position,
            since: self.dropped_at,
        };
        Some((record.item(definitions)?, spot))
    }
}

/// What came of giving someone an item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GiveItem {
    /// The new item has this ID.
    Given(u32),
    NoCharacter,
    /// Their main pack has `MAX_PACK_ITEMS`, or `MAX_SIDE_PACKS` for a pack.
    PackFull,
}

#[cfg(test)]
mod tests {
    use super::definitions::temporary;
    use super::*;
    use crate::enchantments::Enchantment;

    /// Spells on whoever attacks don't count.
    #[test]
    fn crippling_blow_goes_by_the_base_skill() {
        const WAR_MAGIC: u32 = 34;
        const LIGHT_WEAPONS: u32 = 45;
        const MISSILE_WEAPONS: u32 = 47;
        let known = definitions::by_class(temporary());
        let imbued = |class: u32| {
            let own = Own::parse(&"imbue=2".into());
            Stack::with_own(&known[&class], 1, None, own).unwrap()
        };
        let [axe, crossbow, wand] = [31769, 312, 2547].map(imbued);
        let mut stats = CharacterStats::new();
        for attribute in &mut stats.attributes {
            attribute.innate = 240;
        }
        let blows = |stats: &CharacterStats| {
            [
                axe.blow(stats, LIGHT_WEAPONS),
                crossbow.blow(stats, MISSILE_WEAPONS),
                wand.blow(stats, WAR_MAGIC),
            ]
        };
        // 160, 120, and nothing without training
        assert_eq!(blows(&stats), [2.0, 2.0, 1.0]);
        let skill = skills::info(WAR_MAGIC).unwrap();
        stats.train_skill(skill, skill.training_cost, 1).unwrap();
        let before = blows(&stats);
        assert!((before[2] - 2.0).abs() < 0.2, "{before:?}");
        let spells = crate::spells::temporary().into_iter();
        let raised = ["Focus Self", "Strength Self", "Coordination Self"];
        for spell in spells.filter(|it| raised.iter().any(|name| it.name.starts_with(name))) {
            let spell = Enchantment::cast(&spell, 2, 0);
            stats.enchantments.add(spell);
        }
        for skill in [WAR_MAGIC, LIGHT_WEAPONS, MISSILE_WEAPONS] {
            let skill = skills::info(skill).unwrap();
            assert!(stats.untrained_level(skill) > stats.base_untrained_level(skill));
        }
        assert_eq!(blows(&stats), before);
        let plain = Stack::new((*known[&31769]).clone(), 1).unwrap();
        assert_eq!(plain.blow(&stats, LIGHT_WEAPONS), 1.0);
    }

    #[test]
    fn a_worn_cloak_gains_what_its_wearer_earns() {
        let known = definitions::by_class(temporary());
        let new = Stack::new((*known[&definitions::PLAIN_CLOAK]).clone(), 1).unwrap();
        assert_eq!(new.grown(70), None, "nobody wears it");
        let text = |stack: &Stack| stack.own_text().unwrap().to_string();
        let worn = new.begin_to_grow(50).unwrap();
        assert_eq!(text(&worn), "item_experience=750000000;since_experience=50");
        let later = worn.grown(70).unwrap();
        assert_eq!(
            text(&later),
            "item_experience=750000020;since_experience=70"
        );
        // It doesn't matter how often that's counted.
        let latest = worn.grown(1_000).unwrap();
        assert_eq!(later.grown(1_000).unwrap(), latest);
        assert!(latest.is_still(&worn));
        assert!(!new.is_still(&worn));
        let full = worn.grown(u64::MAX).unwrap();
        assert_eq!(Cloak::of(&full).unwrap().experience, 1_000_000_000);
        let apple = Stack::new((*known[&258]).clone(), 1).unwrap();
        assert_eq!(apple.begin_to_grow(50), None);
    }

    #[test]
    fn stacks_have_at_least_one_and_at_most_as_many_as_fit() {
        let class = |class| {
            let mut all = temporary().into_iter();
            all.find(|it| it.class == class).unwrap()
        };
        let [apple, pyreal] = [258, 273].map(class);
        for (definition, amount, valid) in [
            (&apple, 0, false),
            (&apple, 1, true),
            (&apple, 100, true),
            (&apple, 101, false),
            (&apple, 0x1_0001, false),
            (&pyreal, 25_000, true),
            (&pyreal, 25_001, false),
        ] {
            let stack = Stack::new(definition.clone(), amount);
            assert_eq!(stack.is_some(), valid, "{} {amount}", definition.name);
        }
    }

    #[test]
    fn an_item_that_uses_mana_is_still_the_same() {
        let helm = temporary().into_iter().find(|it| it.class == 33607);
        let new = Stack::new(helm.unwrap(), 1).unwrap();
        let worn = new.with_mana(10, Some(100)).unwrap();
        // It uses one every 30 seconds.
        let later = worn.counted(170).unwrap();
        assert_eq!(later.mana().unwrap().0, 8);
        assert!(worn.is_still(&worn) && later.is_still(&worn));
        assert!(new.is_still(&new) && !worn.is_still(&new) && !new.is_still(&worn));
        let refilled = worn.with_mana(20, Some(160)).unwrap();
        assert!(!refilled.is_still(&worn));

        // Without a rate, there's always as much left.
        let mut definition = worn.definition.as_ref().clone();
        definition.mana_rate = None;
        let steady = Stack::new(definition, 1).unwrap();
        let steady = steady.with_mana(10, Some(100)).unwrap();
        assert_eq!(steady.counted(u32::MAX).unwrap().mana().unwrap().0, 10);
    }

    /// What the six kinds of stones took in the captures, and of what
    #[test]
    fn mana_stones_round_down_what_they_take() {
        let mana_stone = temporary().into_iter().find(|it| it.class == 2434).unwrap();
        let takes = |efficiency, mana| {
            let efficiency = Some(efficiency);
            let definition = Definition {
                efficiency,
                ..mana_stone.clone()
            };
            Stack::new(definition, 1).unwrap().takes(mana)
        };
        for (efficiency, had, took) in [
            (0.1, 549, 54),
            (0.1, 90, 9),
            (0.25, 4667, 1166),
            (0.6, 1618, 970),
            (1.2, 1984, 2380),
            (2.0, 2834, 5668),
            (3.0, 9334, 28_002),
            // As a float, that's a bit less than 29.
            (0.29, 100, 29),
        ] {
            assert_eq!(takes(efficiency, had), Some(took));
        }
        assert_eq!(takes(3.0, u32::MAX), Some(u32::MAX));
        assert_eq!([takes(0.1, 9), takes(0.1, 10)], [Some(0), Some(1)]);
        let apple = Stack::new(temporary().swap_remove(0), 1).unwrap();
        assert_eq!((apple.takes(100), apple.charge()), (None, None));
    }

    #[test]
    fn mana_charges_can_be_empty_too() {
        let charge = temporary().into_iter().find(|it| it.class == 4616).unwrap();
        let charge = Stack::new(charge, 1).unwrap();
        assert_eq!(charge.charge(), Some(1000));
        let empty = charge.with_charge(0).unwrap();
        assert_eq!((empty.charge(), empty.icon_effects()), (Some(0), None));
        let [gives, drains] = [&charge, &empty].map(|it| it.use_text().unwrap());
        assert!(gives.contains("give the stone's stored Mana"), "{gives}");
        assert!(drains.contains("destroy that item"), "{drains}");
        assert_eq!(empty.with_charge(70).unwrap().charge(), Some(70));
    }

    /// Definitions can be anything, and adding up must not fail.
    #[test]
    fn the_value_and_burden_of_a_stack_have_a_limit() {
        let apple = temporary().swap_remove(0);
        let heavy = Definition {
            value: u32::MAX,
            burden: u32::MAX,
            ..apple
        };
        let stack = Stack::new(heavy, 2).unwrap();
        assert_eq!([stack.value(), stack.burden()], [u32::MAX; 2]);
    }
}
