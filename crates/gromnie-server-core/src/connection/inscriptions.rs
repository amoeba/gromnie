//! Inscribing items, and what an item looks like up close.

use std::sync::Arc;

use asheron_rs::enums::{
    ArmorHighlightMask, GameEvent, ItemType, ItemXpStyle, MaterialType, ObjectDescriptionFlag,
    PropertyBool, PropertyDataId, PropertyFloat, PropertyInt, PropertyInt64, PropertyString,
    ResistHighlightMask, SkillId, WeaponHighlightMask,
};
use asheron_rs::gameactions::WritingSetInscription;
use asheron_rs::gameevents::{ItemQueryItemManaResponse, ItemSetAppraiseInfo};
use asheron_rs::types::{ArmorProfile, LayeredSpellId, ObjectId, PackableList, WeaponProfile};

use super::Connection;
use super::examine::{
    ARMOR_HIGHLIGHT, ARMOR_PROFILE, RESIST_HIGHLIGHT, SPELL_BOOK, WEAPON_HIGHLIGHT, WEAPON_PROFILE,
    int, properties, with_data_id, with_floats, with_int64s, with_more_bools,
};
use super::item_spells::WatchedMana;
use super::items::parse;
use super::spells::layered;
use crate::armor::{self, Armor};
use crate::cloaks::{self, Cloak};
use crate::dyes::shows_dyeable;
use crate::enchantments::{Enchantments, WeaponAura};
use crate::healing::Kit;
use crate::items::inscriptions::{Inscription, MAX_INSCRIPTION_LENGTH};
use crate::items::requirements::Requirement;
use crate::items::{Definition, Own, Stack, Weapon, is_item_id};
use crate::lockpicks;
use crate::protocol;
use crate::world::Presence;

/// The layer of a spell that works on the item now: the highest bit of the whole number, as in
/// the captures.
const WORKS: u16 = 0x8000;
/// What retail sent about every lockpick, without saying what it adds to the skill.
const LOCKPICK_PERCENT: i32 = 100;
/// What retail said about using every scroll.
const READ: &str = "Use this item to attempt to learn its spell.";

/// Have the client start an item's description with its workmanship. It's
/// `PrependWorkmanship` in ACE's `AppraisalLongDescDecorations.cs`. Retail sent more only
/// about items with gems, and for 19 of 2,347 others.
const WITH_WORKMANSHIP: i32 = 1;

/// Where clients find up to four requirements: the kind, the skill or attribute, and how much
/// of it.
const REQUIREMENTS: [[PropertyInt; 3]; 4] = [
    [
        PropertyInt::WieldRequirements,
        PropertyInt::WieldSkillType,
        PropertyInt::WieldDifficulty,
    ],
    [
        PropertyInt::WieldRequirements2,
        PropertyInt::WieldSkillType2,
        PropertyInt::WieldDifficulty2,
    ],
    [
        PropertyInt::WieldRequirements3,
        PropertyInt::WieldSkillType3,
        PropertyInt::WieldDifficulty3,
    ],
    [
        PropertyInt::WieldRequirements4,
        PropertyInt::WieldSkillType4,
        PropertyInt::WieldDifficulty4,
    ],
];

/// What clients highlight for each of `armor::KINDS`.
const ARMOR_HIGHLIGHTS: [ArmorHighlightMask; armor::KINDS.len()] = [
    ArmorHighlightMask::SLASHING_PROTECTION,
    ArmorHighlightMask::PIERCING_PROTECTION,
    ArmorHighlightMask::BLUDGEONING_PROTECTION,
    ArmorHighlightMask::COLD_PROTECTION,
    ArmorHighlightMask::FIRE_PROTECTION,
    ArmorHighlightMask::ACID_PROTECTION,
    ArmorHighlightMask::ELECTRICAL_PROTECTION,
];

/// What there is to know about an item.
pub(super) struct ItemSheet {
    pub(super) value: u32,
    /// With everything that's in it.
    pub(super) burden: u32,
    /// How many pages a book has, and can have. The second is what the client is told
    /// when the book is opened, as in retail.
    pub(super) pages: Option<(u32, u32)>,
    /// How often it can still be used, and how often a new one can, if it's used up bit
    /// by bit.
    pub(super) uses: Option<(u16, u16)>,
    /// What it does for whoever heals someone with it.
    pub(super) kit: Option<Kit>,
    pub(super) is_lockpick: bool,
    pub(super) inscription: Option<Inscription>,
    /// `BondedStatus` and `AttunedStatus`
    pub(super) bonded: Option<u8>,
    pub(super) attuned: Option<u8>,
    /// 0 if no vendor buys it.
    pub(super) sellable: Option<u8>,
    /// What someone needs to wear or hold it.
    pub(super) requirements: Vec<Requirement>,
    pub(super) description: Option<String>,
    /// How to use it.
    pub(super) use_text: Option<String>,
    pub(super) short_description: Option<String>,
    /// The spell that it teaches or casts, and whether it's the former.
    pub(super) spell: Option<u16>,
    pub(super) is_scroll: bool,
    /// Its number, and how many seconds it takes.
    pub(super) cooldown: Option<(u16, u32)>,
    /// 1 if using it doesn't use it up.
    pub(super) unlimited_use: Option<u8>,
    /// The skill that someone needs to use it, and how much of it.
    pub(super) use_skill: Option<(u32, u32)>,
    /// How much experience it takes, if it gives an augmentation.
    pub(super) augmentation_cost: Option<u32>,
    /// 1 if a pot of dye works on it, which stays like that after dyeing it, and 0 if the client
    /// is told that none does.
    pub(super) dyeable: Option<u8>,
    /// Those that it casts while someone wears it.
    pub(super) magic: Option<Magic>,
    pub(super) stone: Option<Stone>,
    /// The spells that work on the item itself now: its own, and those that someone cast on it.
    pub(super) working: Enchantments,
    pub(super) cloak: Option<Cloak>,
    /// How it protects whoever wears it.
    pub(super) armor: Option<Armor>,
    pub(super) weapon: Option<WeaponSheet>,
    pub(super) wand: Option<WandSheet>,
    pub(super) workmanship: Option<u32>,
    /// How many items were salvaged for it, if it's a bag of salvage.
    pub(super) salvaged_items: Option<u32>,
    pub(super) material: Option<MaterialType>,
    /// How often it was tinkered, and by whom the last time.
    pub(super) tinkers: Option<u32>,
    pub(super) tinkerer: Option<Arc<str>>,
    /// `ImbuedEffectType`, and who did that.
    pub(super) imbue: Option<u32>,
    pub(super) imbuer: Option<Arc<str>>,
}

/// The spells of an item, and its mana for them.
pub(super) struct Magic {
    spells: Vec<u16>,
    spellcraft: u32,
    difficulty: Option<u32>,
    /// `SkillId`: another skill that someone needs, and how much of it.
    skill: Option<(u32, u32)>,
    mana: u32,
    max_mana: u32,
    /// How much of it they use each second. `None` for spells that only work when someone uses
    /// the item.
    rate: Option<f32>,
}

impl Magic {
    fn of(stack: &Stack) -> Option<Self> {
        let definition = &stack.definition;
        let (mana, max_mana) = stack.mana()?;
        Some(Self {
            spells: definition.spells(),
            spellcraft: definition.spellcraft.unwrap_or(0),
            difficulty: definition.difficulty,
            skill: definition.magic_skill.zip(definition.magic_skill_level),
            mana,
            max_mana,
            rate: definition.mana_rate,
        })
    }
}

/// What there is to know about a mana stone or a mana charge.
pub(super) struct Stone {
    /// How much it gives to other items.
    charge: u32,
    /// `Definition::efficiency` and `break_chance`
    efficiency: Option<f64>,
    break_chance: Option<f64>,
}

impl Stone {
    fn of(stack: &Stack) -> Option<Self> {
        Some(Self {
            charge: stack.charge()?,
            efficiency: stack.definition.efficiency,
            break_chance: stack.definition.break_chance,
        })
    }
}

/// What a wand, orb or staff adds to the skills and spells of whoever holds it.
pub(super) struct WandSheet {
    /// `Stack::melee_defense`
    melee_defense: f64,
    /// `Definition::mana_conversion`
    mana_conversion: f32,
    /// `Definition::damage_type` and `spell_damage`
    spell_damage: Option<(u32, f32)>,
    /// What spells on it, and on whoever holds it, change about it.
    aura: WeaponAura,
}

impl WandSheet {
    fn of(stack: &Stack, aura: WeaponAura) -> Option<Self> {
        let definition = &stack.definition;
        (definition.kind == ItemType::CASTER.bits()).then(|| Self {
            melee_defense: stack.melee_defense(),
            mana_conversion: definition.mana_conversion.unwrap_or(0.0),
            spell_damage: definition.damage_type.zip(definition.spell_damage),
            // Wands do no damage of their own.
            aura: WeaponAura {
                damage: 0.0,
                attack: 0.0,
                haste: 0.0,
                ..aura
            },
        })
    }
}

/// What a weapon does.
pub(super) struct WeaponSheet {
    weapon: Weapon,
    /// `WeaponType`
    kind: Option<u32>,
    /// What it multiplies the damage of what it shoots by, and how fast it shoots that.
    factor: f32,
    missile_speed: f32,
    /// What spells on it, and on whoever holds it, change about it.
    aura: WeaponAura,
    /// `Stack::melee_defense`
    melee_defense: f64,
    /// `Stack::attack`
    attack: f64,
}

impl WeaponSheet {
    /// `None` for skills that the client doesn't know.
    fn profile(&self) -> Option<WeaponProfile> {
        let Weapon {
            damage,
            kind,
            skill,
            time,
            attacks: _,
            targets: _,
        } = &self.weapon;
        Some(WeaponProfile {
            damage_type: *kind,
            speed: self.aura.time(*time),
            skill: SkillId::try_from(i32::try_from(*skill).ok()?).ok()?,
            damage: (damage.most + self.aura.damage).max(0.0) as u32,
            variance: damage.variance.into(),
            modifier: self.factor.into(),
            length: 0.0, // For all weapons in the captures
            max_velocity: self.missile_speed.into(),
            offsense: self.attack + f64::from(self.aura.attack),
            max_velocity_estimated: 0,
        })
    }
}

/// What spells changed about a weapon or a wand, and which of that they made better. `None` if
/// they changed nothing. In the captures, this was the same for all kinds of weapons. ACE leaves
/// out what bows and others that shoot get for attacks (`WeaponProfile.cs`).
fn changed(aura: &WeaponAura) -> Option<[WeaponHighlightMask; 2]> {
    let all = [
        (WeaponHighlightMask::ATTACK_SKILL, aura.attack),
        (WeaponHighlightMask::MELEE_DEFENSE, aura.defense),
        (WeaponHighlightMask::SPEED, aura.haste),
        (WeaponHighlightMask::DAMAGE, aura.damage),
    ];
    let those = |is_one: fn(f32) -> bool| {
        let those = all.iter().filter(|(_, points)| is_one(*points));
        those
            .map(|(which, _)| *which)
            .collect::<WeaponHighlightMask>()
    };
    let changed = those(|points| points != 0.0);
    (!changed.is_empty()).then(|| [changed, those(|points| points > 0.0)])
}

/// The same for what only wands have. In the captures, nothing was marked if it stayed 0.
fn changed_magic(wand: &WandSheet) -> Option<[ResistHighlightMask; 2]> {
    let mana_conversion = wand.mana_conversion * (wand.aura.mana_conversion - 1.0);
    let all = [
        (ResistHighlightMask::MANA_CONVERSION_MOD, mana_conversion),
        (
            ResistHighlightMask::ELEMENTAL_DAMAGE_MOD,
            wand.aura.spell_damage,
        ),
    ];
    let mut marks = [ResistHighlightMask::empty(); 2];
    for (which, more) in all {
        marks[0].set(which, more != 0.0);
        marks[1].set(which, more > 0.0);
    }
    (!marks[0].is_empty()).then_some(marks)
}

/// Whether players can inscribe this. The client only offers it for items with
/// the flag.
fn is_inscribable(definition: &Definition) -> bool {
    let behavior = ObjectDescriptionFlag::from_bits_retain(definition.behavior);
    // What's on a stack would be lost when it's merged with another.
    behavior.contains(ObjectDescriptionFlag::INSCRIBABLE) && definition.max_stack == 1
}

/// Line breaks are the only control characters that belong in an inscription.
/// Clients can't show all others.
fn is_inscription(text: &str) -> bool {
    text.chars().count() <= MAX_INSCRIPTION_LENGTH as usize
        && !text.contains(|c: char| c.is_control() && c != '\n')
        && protocol::is_encodable(text)
}

/// What retail sent about items of the kinds that there are.
///
/// TODO: It also sent how to use most other things, which can be in `Definition::use_text`,
/// what eating them does and whether a pack is open.
pub(super) fn describe(target: u32, sheet: ItemSheet) -> ItemSetAppraiseInfo {
    let mut ints = vec![
        (PropertyInt::EncumbranceVal, int(sheet.burden)),
        (PropertyInt::Value, int(sheet.value)),
    ];
    if let Some((pages, max_pages)) = sheet.pages {
        ints.push((PropertyInt::AppraisalPages, int(pages)));
        ints.push((PropertyInt::AppraisalMaxPages, int(max_pages)));
    }
    // The name of a bag says how many units it has.
    if let Some((left, max)) = sheet.uses.filter(|_| sheet.salvaged_items.is_none()) {
        ints.push((PropertyInt::MaxStructure, max.into()));
        ints.push((PropertyInt::Structure, left.into()));
    }
    if let Some(kit) = &sheet.kit {
        ints.push((PropertyInt::BoostValue, int(kit.bonus)));
    }
    if sheet.is_lockpick {
        ints.push((
            PropertyInt::AppraisalLockpickSuccessPercent,
            LOCKPICK_PERCENT,
        ));
    }
    if let Some(armor) = &sheet.armor {
        let level = i64::from(armor.level) + sheet.working.item_armor();
        let level = level.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        ints.push((PropertyInt::ArmorLevel, level));
    }
    if let Some(magic) = &sheet.magic {
        ints.push((PropertyInt::ItemSpellcraft, int(magic.spellcraft)));
        ints.push((PropertyInt::ItemCurMana, int(magic.mana)));
        ints.push((PropertyInt::ItemMaxMana, int(magic.max_mana)));
        // Retail sent none for items that need no Arcane Lore at all, but also 0 for some.
        let difficulty = magic.difficulty.map(int);
        ints.extend(difficulty.map(|it| (PropertyInt::ItemDifficulty, it)));
        if let Some((skill, level)) = magic.skill {
            ints.push((PropertyInt::AppraisalItemSkill, int(skill)));
            ints.push((PropertyInt::ItemSkillLevelLimit, int(level)));
        }
    }
    // The client makes texts of these, such as "Wield requires level 30".
    for (keys, needs) in REQUIREMENTS.into_iter().zip(&sheet.requirements) {
        let numbers = [needs.kind, needs.what, needs.least].map(int);
        ints.extend(keys.into_iter().zip(numbers));
    }
    if let Some((id, _)) = sheet.cooldown {
        ints.push((PropertyInt::SharedCooldown, id.into()));
    }
    if let Some((skill, level)) = sheet.use_skill {
        ints.push((PropertyInt::UseRequiresSkill, int(skill)));
        ints.push((PropertyInt::UseRequiresSkillLevel, int(level)));
    }
    // In the captures, empty ones had 0, all 19,625 times.
    if let Some(stone) = &sheet.stone {
        ints.push((PropertyInt::ItemCurMana, int(stone.charge)));
    }
    let weapon = sheet.weapon.as_ref();
    let profile = weapon.and_then(WeaponSheet::profile);
    if let Some(kind) = weapon.and_then(|weapon| weapon.kind) {
        ints.push((PropertyInt::WeaponType, int(kind)));
    }
    // Retail sent none for bows.
    let attacks = weapon.map_or(0, |weapon| weapon.weapon.attacks);
    if attacks != 0 {
        ints.push((PropertyInt::AttackType, int(attacks)));
    }
    let targets = weapon.map_or(1, |weapon| weapon.weapon.targets);
    if targets != 1 {
        ints.push((PropertyInt::Cleaving, int(targets)));
    }
    if let Some(workmanship) = sheet.workmanship {
        ints.push((PropertyInt::ItemWorkmanship, int(workmanship)));
        ints.push(match sheet.salvaged_items {
            Some(items) => (PropertyInt::NumItemsInMaterial, int(items)),
            None => (PropertyInt::AppraisalLongDescDecoration, WITH_WORKMANSHIP),
        });
    }
    if let Some(tinkers) = sheet.tinkers {
        ints.push((PropertyInt::NumTimesTinkered, int(tinkers)));
    }
    if let Some(imbue) = sheet.imbue {
        ints.push((PropertyInt::ImbuedEffect, int(imbue)));
    }
    if let Some(cloak) = &sheet.cloak {
        ints.extend([
            (PropertyInt::ResistMagic, cloaks::RESISTS_ALL),
            (PropertyInt::EquipmentSetId, cloak.set.number()),
            (PropertyInt::ItemMaxLevel, int(cloak.max_level)),
            (
                PropertyInt::ItemXpStyle,
                ItemXpStyle::ScalesWithLevel as i32,
            ),
            (PropertyInt::CloakWeaveProc, cloak.effect.number()),
        ]);
    }
    if let Some(material) = sheet.material {
        ints.push((PropertyInt::MaterialType, material as i32));
    }
    let bonds = [
        (PropertyInt::Bonded, sheet.bonded),
        (PropertyInt::Attuned, sheet.attuned),
    ];
    let bonds = bonds.into_iter();
    ints.extend(bonds.filter_map(|(key, status)| Some((key, status?.into()))));
    let description = sheet.description;
    let mut strings = Vec::from_iter(description.map(|text| (PropertyString::LongDesc, text)));
    if let Some(inscription) = sheet.inscription {
        strings.push((PropertyString::Inscription, inscription.text));
        strings.push((PropertyString::ScribeName, inscription.scribe));
    }
    if let Some(name) = sheet.tinkerer {
        strings.push((PropertyString::TinkerName, name.to_string()));
    }
    if let Some(name) = sheet.imbuer {
        strings.push((PropertyString::ImbuerName, name.to_string()));
    }
    if sheet.is_scroll {
        strings.push((PropertyString::Use, READ.into()));
    } else if let Some(text) = sheet.use_text {
        strings.push((PropertyString::Use, text));
    }
    if let Some(text) = sheet.short_description {
        strings.push((PropertyString::ShortDesc, text));
    }
    let kit = sheet.kit.iter();
    let mut floats = Vec::from_iter(kit.map(|kit| (PropertyFloat::HealkitMod, kit.factor.into())));
    if let Some(weapon) = weapon.filter(|_| profile.is_some()) {
        let defense = weapon.melee_defense + f64::from(weapon.aura.defense);
        floats.push((PropertyFloat::WeaponDefense, defense));
    }
    // Retail also sent what adds nothing.
    if let Some(wand) = &sheet.wand {
        let bonus = f64::from(wand.mana_conversion) * f64::from(wand.aura.mana_conversion);
        let defense = wand.melee_defense + f64::from(wand.aura.defense);
        floats.push((PropertyFloat::WeaponDefense, defense));
        floats.push((PropertyFloat::ManaConversionMod, bonus));
        // This only came if it added something. With such spells, it also did for wands without a
        // kind of damage. ACE leaves these out (`AppraiseInfo.cs`).
        let more = wand.aura.spell_damage;
        let (kind, factor) = wand.spell_damage.unzip();
        ints.extend(kind.map(|kind| (PropertyInt::DamageType, int(kind))));
        if factor.is_some() || more != 0.0 {
            let factor = f64::from(factor.unwrap_or(1.0)) + f64::from(more);
            floats.push((PropertyFloat::ElementalDamageMod, factor));
        }
    }
    if let Some((_, seconds)) = sheet.cooldown {
        floats.push((PropertyFloat::CooldownDuration, seconds.into()));
    }
    if let Some(rate) = sheet.magic.as_ref().and_then(|magic| magic.rate) {
        floats.push((PropertyFloat::ManaRate, -f64::from(rate)));
    }
    if let Some(stone) = &sheet.stone {
        let numbers = [
            (PropertyFloat::ItemEfficiency, stone.efficiency),
            (PropertyFloat::ManaStoneDestroyChance, stone.break_chance),
        ];
        floats.extend(numbers.into_iter().filter_map(|(key, it)| Some((key, it?))));
    }
    let mut info = with_floats(properties(target, ints, strings), floats);
    let bools = [
        (PropertyBool::IsSellable, sheet.sellable),
        (PropertyBool::UnlimitedUse, sheet.unlimited_use),
        (PropertyBool::Dyable, sheet.dyeable),
    ];
    let bools = bools.into_iter();
    let bools = bools.filter_map(|(key, value)| Some((key, value? != 0)));
    info = with_more_bools(info, bools.collect());
    let cost = sheet.augmentation_cost;
    let cost = cost.map(|cost| (PropertyInt64::AugmentationCost, cost.into()));
    let mut int64s = Vec::from_iter(cost);
    if let Some(cloak) = &sheet.cloak {
        int64s.push((PropertyInt64::ItemTotalXp, cloak.experience as i64));
        int64s.push((PropertyInt64::ItemBaseXp, cloaks::FIRST_LEVEL as i64));
    }
    info = with_int64s(info, int64s);
    let effect = sheet.cloak.and_then(|cloak| cloak.effect.spell());
    if let Some(spell) = effect {
        info = with_data_id(info, PropertyDataId::ProcSpell, spell.into());
    }
    // In the captures, the one that a wand casts when it's used came first.
    let magic = sheet.magic.into_iter().flat_map(|magic| magic.spells);
    let spells = sheet.spell.into_iter().chain(effect).chain(magic);
    // Those that work on the item now come again, or for the first time if someone cast them.
    // Not the auras of whoever holds it: in the captures, none of 24,315 weapons and wands with
    // changed numbers listed one.
    let working = sheet.working.working_spells().into_iter();
    let working = working.map(|spell| LayeredSpellId {
        layer: WORKS,
        ..layered(spell)
    });
    let spells = spells.map(layered);
    let list: Vec<_> = spells.chain(working).collect();
    if !list.is_empty() {
        info.flags |= SPELL_BOOK;
        info.spell_book = Some(PackableList {
            count: list.len() as u32,
            list,
        });
    }
    if let Some(armor) = sheet.armor {
        let working = &sheet.working;
        let more = armor::KINDS.map(|kind| working.item_factor(kind));
        let mut factors = armor.factors.into_iter().zip(more);
        let mut next = || factors.next().map_or(1.0, |(factor, more)| factor + more);
        let [slashing, piercing, bludgeoning, cold, fire, acid, lightning] =
            std::array::from_fn(|_| next());
        info.flags |= ARMOR_PROFILE;
        info.armor_profile = Some(ArmorProfile {
            prot_slashing: slashing,
            prot_piercing: piercing,
            prot_bludgeoning: bludgeoning,
            prot_cold: cold,
            prot_fire: fire,
            prot_acid: acid,
            prot_nether: 1.0, // For all armor in the captures
            prot_lightning: lightning,
        });
        let changes = ARMOR_HIGHLIGHTS.into_iter().zip(more);
        let level = (ArmorHighlightMask::ARMOR_LEVEL, working.item_armor() as f32);
        let (mut changed, mut better) = (ArmorHighlightMask::empty(), ArmorHighlightMask::empty());
        for (highlight, more) in changes.chain([level]) {
            changed.set(highlight, more != 0.0);
            better.set(highlight, more > 0.0);
        }
        if !changed.is_empty() {
            info.flags |= ARMOR_HIGHLIGHT;
            info.armor_highlight = Some(changed);
            info.armor_color = Some(better);
        }
    }
    if profile.is_some() {
        info.flags |= WEAPON_PROFILE;
        info.weapon_profile = profile;
    }
    if let Some([changed, better]) = sheet.wand.as_ref().and_then(changed_magic) {
        info.flags |= RESIST_HIGHLIGHT;
        info.resist_highlight = Some(changed);
        info.resist_color = Some(better);
    }
    let weapon = sheet.weapon.filter(|_| info.weapon_profile.is_some());
    let aura = weapon.map(|weapon| weapon.aura);
    let aura = aura.or(sheet.wand.map(|wand| wand.aura));
    if let Some([changed, better]) = aura.as_ref().and_then(changed) {
        info.flags |= WEAPON_HIGHLIGHT;
        info.weapon_highlight = Some(changed);
        info.weapon_color = Some(better);
    }
    info
}

impl Connection {
    /// An item that the player may examine, and its burden with everything that's
    /// in it. `None` if they neither see nor carry it, so nobody can find out that
    /// it exists. Everything that shows items to players has to be in here.
    async fn find_item(&self, id: u32) -> Option<(Stack, u32)> {
        let in_sight = self
            .presence
            .as_ref()
            .and_then(|p| p.item_in_sight(id, (self.now_fn)()));
        if let Some(stack) = in_sight {
            // Only empty packs can lie on the ground or be for sale.
            let burden = stack.burden();
            return Some((stack, burden));
        }
        if !is_item_id(id) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await?;
        let item = inventory.items().iter().find(|item| item.id == id)?;
        let contents = inventory.contents(id).map(|item| item.stack.burden());
        let burden = contents.fold(item.stack.burden(), u32::saturating_add);
        Some((item.stack.clone(), burden))
    }

    /// Tell the client how much mana an item has left. Retail said that it couldn't about
    /// items without mana, and about what isn't there.
    ///
    /// Retail said it again every 5 seconds, until the client asked about nothing or about
    /// something else. This only does so while the item's spells use mana, as nothing changes
    /// for others.
    pub(super) async fn handle_query_item_mana(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        let Some(id) = protocol::parse_query_item_mana(data) else {
            self.log(&format!("UNPARSEABLE_QUERY_MANA size={}", data.len()));
            return Vec::new();
        };
        self.watched_mana = None;
        let now = (self.now_fn)();
        let may_ask = |it: &Presence| it.may_examine(now) == Some(true);
        // The client asks about 0 when nothing is selected.
        if id == 0 || !self.presence.as_ref().is_some_and(may_ask) {
            return Vec::new();
        }
        let watched = self.watched_mana.insert(WatchedMana::new(id));
        let presence = self.presence.as_ref();
        if let Some(mana) = presence.and_then(|it| it.mana_left(now, id)) {
            watched.repeat(now);
            return self.build_item_mana(id, Some(mana));
        }
        let found = self.find_item(id).await;
        let mana = found.and_then(|(stack, _)| stack.mana());
        self.build_item_mana(id, mana)
    }

    /// How much mana an item has left, and how much a new one has. `None` if it has none.
    pub(super) fn build_item_mana(&mut self, id: u32, mana: Option<(u32, u32)>) -> Vec<Vec<u8>> {
        let answer = ItemQueryItemManaResponse {
            object_id: ObjectId(id),
            mana: mana.map_or(0.0, |(left, max)| left as f32 / max.max(1) as f32),
            success: mana.is_some(),
        };
        self.build_event(GameEvent::ItemQueryItemManaResponse, &answer)
    }

    /// Look closely at an item. `None` if the player may not.
    pub(super) async fn examine_item(&self, id: u32) -> Option<ItemSheet> {
        let (stack, burden) = self.find_item(id).await?;
        let sheet = self.examine_stack(id, &stack).await;
        Some(ItemSheet { burden, ..sheet })
    }

    /// The same for one that the player is known to see.
    pub(super) async fn examine_stack(&self, id: u32, stack: &Stack) -> ItemSheet {
        let book = self.load_book(id, &stack.definition).await.ok().flatten();
        // What vendors sell isn't an item yet, so nobody wrote on it.
        let inscription = match is_item_id(id) {
            true => self.load_inscription(id).await,
            false => None,
        };
        // Everything with workmanship had a description, which was its name for many. Bags
        // of salvage only had a short one, and what was tailored had an empty one.
        let workmanship = stack.workmanship();
        let salvaged_items = stack.salvaged_items();
        let values = stack.own.as_ref().map(Own::values);
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let working = presence.map(|it| it.spells_on(now, id, stack));
        let working = working.unwrap_or_default();
        let aura = self.presence.as_ref().map(|it| it.weapon_aura(id));
        let aura = aura.unwrap_or_default().and(&working);
        let has_name = workmanship.is_some() && salvaged_items.is_none();
        let name = has_name.then(|| stack.definition.name.clone());
        let tailored = values
            .and_then(|it| it.name.as_ref())
            .map(|_| String::new());
        let description = stack.definition.description.clone();
        let description = description.or(tailored).or(name);
        let cloak = Cloak::of(stack);
        ItemSheet {
            value: stack.value(),
            burden: stack.burden(),
            pages: book.map(|book| (book.pages.len() as u32, book.max_pages)),
            uses: stack.uses(),
            kit: Kit::of(&stack.definition),
            is_lockpick: lockpicks::bonus(&stack.definition).is_some(),
            inscription,
            bonded: stack.definition.bonded,
            attuned: stack.definition.attuned,
            sellable: stack.definition.sellable,
            requirements: stack.definition.requirements().unwrap_or_default(),
            description,
            use_text: stack.use_text(),
            short_description: stack.definition.short_description.clone(),
            spell: stack.definition.spell,
            is_scroll: stack.definition.teaches().is_some(),
            cooldown: stack.definition.cooldown(),
            unlimited_use: stack.definition.unlimited_use,
            use_skill: stack.definition.use_skill(),
            augmentation_cost: stack.definition.augmentation_cost,
            dyeable: match cloak {
                // Retail said so about all of them.
                Some(_) => Some(0),
                None => shows_dyeable(stack.class()).then_some(1),
            },
            cloak,
            magic: Magic::of(stack),
            stone: Stone::of(stack),
            working,
            armor: Armor::of(&stack.definition),
            weapon: stack.definition.any_weapon().map(|weapon| WeaponSheet {
                weapon,
                kind: stack.definition.weapon_type,
                factor: stack.definition.damage_factor.unwrap_or(1.0),
                missile_speed: stack.definition.missile_speed.unwrap_or(0.0),
                aura,
                melee_defense: stack.melee_defense(),
                attack: stack.attack(),
            }),
            wand: WandSheet::of(stack, aura),
            workmanship,
            salvaged_items,
            material: stack.own.as_ref().and_then(Own::material),
            tinkers: values.and_then(|it| it.tinkers),
            tinkerer: values.and_then(|it| it.tinkerer.clone()),
            imbue: values.and_then(|it| it.imbue),
            imbuer: values.and_then(|it| it.imbuer.clone()),
        }
    }

    /// Items can be used without their inscription, so a failure only leaves it
    /// out.
    pub(super) async fn load_inscription(&self, item: u32) -> Option<Inscription> {
        match self.store.inscription(item).await {
            Ok(inscription) => inscription,
            Err(err) => {
                self.log(&format!("STORE_ERROR inscription({item}): {err}"));
                None
            }
        }
    }

    /// Write on an item that the player carries, or remove what they wrote. As in
    /// retail, there's no answer: the client shows what the player typed, and
    /// asks about the item when they examine it again. Only trades have one, so that
    /// the player doesn't believe that it worked.
    ///
    /// Players who are gagged can still inscribe, as in ACE.
    pub(super) async fn handle_inscribe(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(set) = parse::<WritingSetInscription>(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_INSCRIPTION size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        let id = set.object_id.0;
        if !self.has_character()
            || !is_item_id(id)
            || !is_inscription(&set.inscription)
            || !self.flow.inscriptions.allow((self.now_fn)(), "")
        {
            return Vec::new();
        }
        // The other player agrees to an item as it is.
        if self.is_traded(id) {
            return self.build_status("You can't inscribe what you offer in a trade.");
        }
        let (character_id, name) = self.actor_identity();
        let Some(inventory) = self.load_items(character_id).await else {
            return Vec::new();
        };
        let mut items = inventory.items().iter();
        if !items.any(|item| item.id == id && is_inscribable(&item.stack.definition)) {
            return Vec::new();
        }
        let inscription = Inscription {
            scribe_id: character_id,
            scribe: name,
            text: set.inscription,
        };
        // Another connection may play the character now, and offer the item.
        let Some(_locks) = self.lock_items(None).await else {
            return Vec::new();
        };
        if let Err(err) = self.store.inscribe(id, &inscription).await {
            self.log(&format!("STORE_ERROR inscribe({id}): {err}"));
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::temporary;

    #[test]
    fn stacks_cannot_be_inscribed_even_if_they_have_the_flag() {
        let all = temporary().into_iter();
        let mut inscribable: Vec<_> = all.filter(is_inscribable).collect();
        let names: Vec<_> = inscribable.iter().map(|d| &*d.name).collect();
        for name in ["Handy Healing Kit", "Sack", "Dagger", "Cowl", "Ust"] {
            assert!(names.contains(&name), "{name}");
        }
        for name in ["Pyreal", "Apple", "Letter From Home", "Guide to Chat"] {
            assert!(!names.contains(&name), "{name}");
        }
        inscribable[0].max_stack = 2;
        assert!(!is_inscribable(&inscribable[0]));
    }

    #[test]
    fn what_spells_made_worse_is_changed_but_not_better() {
        let aura = WeaponAura {
            damage: 2.0,
            attack: -0.03,
            haste: -10.0,
            ..WeaponAura::default()
        };
        let better = WeaponHighlightMask::DAMAGE;
        let worse = WeaponHighlightMask::ATTACK_SKILL | WeaponHighlightMask::SPEED;
        assert_eq!(changed(&aura), Some([better | worse, better]));
        assert_eq!(changed(&WeaponAura::default()), None);
    }

    #[test]
    fn what_spells_made_worse_about_wands_is_changed_but_not_better() {
        let marks = |mana_conversion, aura| {
            changed_magic(&WandSheet {
                melee_defense: 1.0,
                mana_conversion,
                spell_damage: None,
                aura,
            })
        };
        let aura = WeaponAura {
            mana_conversion: 0.9,
            spell_damage: 0.01,
            ..WeaponAura::default()
        };
        let better = ResistHighlightMask::ELEMENTAL_DAMAGE_MOD;
        let worse = ResistHighlightMask::MANA_CONVERSION_MOD;
        assert_eq!(marks(0.05, aura), Some([better | worse, better]));
        assert_eq!(marks(0.0, aura), Some([better, better]));
        assert_eq!(marks(0.05, WeaponAura::default()), None);
    }
}
