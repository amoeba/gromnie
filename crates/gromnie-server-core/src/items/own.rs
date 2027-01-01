//! What makes an item different from others of its class, such as its workmanship.
//!
//! It's stored with the item as text, such as "value=697;armor=87". Most items have none:
//! they're what their definition says. Those that do can't be in stacks.

use std::sync::Arc;

use asheron_rs::enums::{IconHighlight, ImbuedEffectType, ItemType, MaterialType, Usable};

use super::Definition;
use super::enchanted::Enchanted;
use crate::cloaks;

/// These values are its own. The first eight, those of its look and those of its magic replace
/// those of its definition.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    pub value: Option<u32>,
    pub burden: Option<u32>,
    pub armor: Option<u32>,
    pub damage: Option<u32>,
    /// The next two are in hundredths.
    pub damage_variance: Option<u32>,
    pub damage_factor: Option<u32>,
    /// From 0 to 1, and instead of `damage_variance`: what granite made of it doesn't fit in
    /// hundredths.
    pub tinkered_variance: Option<f32>,
    pub weapon_time: Option<u32>,
    /// By how many percent it raises Melee Defense in the hand of whoever fights with it.
    pub melee_defense: Option<u32>,
    /// The same for the skill that they attack with, if it's no bow or the like.
    pub attack: Option<u32>,
    /// `MaterialType`
    pub material: Option<u32>,
    /// For a bag of salvage, that of all items in it together.
    pub workmanship: Option<u32>,
    /// How many items were salvaged for it. Only bags of salvage have this.
    pub items: Option<u32>,
    /// How much mana is left for its spells. Without this, it still has all of it.
    pub mana: Option<u32>,
    /// How many seconds its owner had been played when it had that much. Only what someone
    /// wears has this, if its spells work: then they use mana.
    pub since: Option<u32>,
    /// How often it was tinkered.
    pub tinkers: Option<u32>,
    /// `ImbuedEffectType`: what the one imbue does that an item can have. Only Crippling Blow so
    /// far.
    pub imbue: Option<u32>,
    /// Its color: which one of those in its clothing file, which shade of that from 0 to 1,
    /// and the icon that goes with it.
    pub palette: Option<u32>,
    pub shade: Option<f32>,
    pub icon: Option<u32>,
    /// Which files it looks like, and its name, if those are from another item: see `tailoring`.
    pub setup: Option<u32>,
    pub clothing: Option<u32>,
    pub name: Option<Arc<str>>,
    /// The palette that its colors replace, if `clothing` is there and it isn't the usual one.
    pub base_palette: Option<u32>,
    /// The next two are for wands: by how many percent it raises Mana Conversion, and the number of
    /// the spell that whoever holds it can cast with it.
    pub mana_conversion: Option<u32>,
    pub spell: Option<u32>,
    /// How strong its spells are, and how much Arcane Lore they need.
    pub spellcraft: Option<u32>,
    pub difficulty: Option<u32>,
    /// `SkillId`: another skill that they need, and how much of it.
    pub magic_skill: Option<u32>,
    pub magic_skill_level: Option<u32>,
    /// How much mana a new one has.
    pub max_mana: Option<u32>,
    /// The next two are for cloaks: the highest level that it can have, and how much experience it
    /// has.
    pub max_level: Option<u32>,
    pub item_experience: Option<u64>,
    /// How much its owner had earned, as `CharacterStats::item_experience`, when it had that much.
    /// Only a cloak that someone wears has this: then it gains what they earn.
    pub since_experience: Option<u64>,
    /// How many seconds its spells take to use up a point of mana, at least 1. That's the rate that
    /// players see. As in retail, `mana` only counts it every 5 seconds, so 24 is really 25.
    pub mana_time: Option<u32>,
    /// The numbers of the spells that work while someone wears or holds it.
    pub own_spells: Option<Vec<u16>>,
    /// What players read about it, such as "Staff of Frost".
    pub description: Option<Arc<str>>,
    /// The name of the player who did it last.
    pub tinkerer: Option<Arc<str>>,
    /// The name of the player who imbued it, which doesn't make them its last tinkerer.
    pub imbuer: Option<Arc<str>>,
    /// The spells that someone cast on it.
    pub spells: Option<Enchanted>,
}

/// The spells that someone cast on it have one of two names, which say whether someone carries
/// it, or their ends are by the clock: see `Enchanted`.
const CARRIED: &str = "spells";
const BY_CLOCK: &str = "clock_spells";
const TINKERER: &str = "tinkerer";
const IMBUER: &str = "imbuer";
const SHADE: &str = "shade";
const TINKERED_VARIANCE: &str = "tinkered_variance";
const ITEM_EXPERIENCE: &str = "item_experience";
const SINCE_EXPERIENCE: &str = "since_experience";
const OWN_SPELLS: &str = "own_spells";
const DESCRIPTION: &str = "description";
const NAME: &str = "name";

const CRIPPLING_BLOW: u32 = ImbuedEffectType::CripplingBlow as u32;

/// What's behind the icon of an item with Crippling Blow, from ACE's `IconUnderlay` in
/// `RecipeManager.cs`.
const CRIPPLING_BLOW_UNDERLAY: u32 = 0x3357;

/// The bags of salvage that NPCs give are always full. They're only called this, without the
/// number of units that all others have in their name.
const FULL_BAG: &str = "Salvage";

/// How to use a wand with a spell, as in the captures: only while holding it, and from afar.
const ON_CREATURES: u32 = Usable::SOURCE_UNUSABLE
    .union(Usable::SOURCE_WIELDED)
    .union(Usable::TARGET_REMOTE)
    .union(Usable::TARGET_NO_APPROACH)
    .bits();

/// As in `Definition::spells`
fn numbers(spells: &[u16]) -> String {
    let numbers: Vec<_> = spells.iter().map(u16::to_string).collect();
    numbers.join(" ")
}

impl Values {
    /// Each number with the name that it has in the text.
    fn named(&mut self) -> [(&'static str, &mut Option<u32>); 30] {
        [
            ("value", &mut self.value),
            ("burden", &mut self.burden),
            ("armor", &mut self.armor),
            ("damage", &mut self.damage),
            ("damage_variance", &mut self.damage_variance),
            ("damage_factor", &mut self.damage_factor),
            ("weapon_time", &mut self.weapon_time),
            ("melee_defense", &mut self.melee_defense),
            ("attack", &mut self.attack),
            ("material", &mut self.material),
            ("workmanship", &mut self.workmanship),
            ("items", &mut self.items),
            ("mana", &mut self.mana),
            ("since", &mut self.since),
            ("tinkers", &mut self.tinkers),
            ("imbue", &mut self.imbue),
            ("palette", &mut self.palette),
            ("icon", &mut self.icon),
            ("setup", &mut self.setup),
            ("clothing", &mut self.clothing),
            ("base_palette", &mut self.base_palette),
            ("mana_conversion", &mut self.mana_conversion),
            ("spell", &mut self.spell),
            ("spellcraft", &mut self.spellcraft),
            ("difficulty", &mut self.difficulty),
            ("magic_skill", &mut self.magic_skill),
            ("magic_skill_level", &mut self.magic_skill_level),
            ("max_mana", &mut self.max_mana),
            ("max_level", &mut self.max_level),
            ("mana_time", &mut self.mana_time),
        ]
    }

    /// `None` if it makes no sense, or has something that this version doesn't know.
    fn parse(text: &str) -> Option<Self> {
        let mut values = Self::default();
        for part in text.split(';') {
            let (name, number) = part.split_once('=')?;
            let text = match name {
                TINKERER => Some(&mut values.tinkerer),
                IMBUER => Some(&mut values.imbuer),
                DESCRIPTION => Some(&mut values.description),
                NAME => Some(&mut values.name),
                _ => None,
            };
            if let Some(text) = text {
                if number.is_empty() || text.replace(number.into()).is_some() {
                    return None;
                }
                continue;
            }
            if name == OWN_SPELLS {
                let spells = number.split(' ').map(|it| it.parse().ok());
                let spells = spells.collect::<Option<_>>()?;
                if values.own_spells.replace(spells).is_some() {
                    return None;
                }
                continue;
            }
            let experience = match name {
                ITEM_EXPERIENCE => Some(&mut values.item_experience),
                SINCE_EXPERIENCE => Some(&mut values.since_experience),
                _ => None,
            };
            if let Some(experience) = experience {
                if experience.replace(number.parse().ok()?).is_some() {
                    return None;
                }
                continue;
            }
            if [CARRIED, BY_CLOCK].contains(&name) {
                let spells = Enchanted::parse(number, name == CARRIED)?;
                if values.spells.replace(spells).is_some() {
                    return None;
                }
                continue;
            }
            let share = match name {
                SHADE => Some(&mut values.shade),
                TINKERED_VARIANCE => Some(&mut values.tinkered_variance),
                _ => None,
            };
            if let Some(share) = share {
                let number = number.parse().ok();
                let number = number.filter(|number| (0.0..=1.0).contains(number))?;
                if share.replace(number).is_some() {
                    return None;
                }
                continue;
            }
            let mut named = values.named().into_iter();
            let (_, value) = named.find(|(other, _)| *other == name)?;
            if value.replace(number.parse().ok()?).is_some() {
                return None;
            }
        }
        let is_spell = |spell| u16::try_from(spell).is_ok();
        let fits = values.spell.is_none_or(is_spell)
            && values.mana_time != Some(0)
            && cloaks::is_possible(values.max_level, values.item_experience)
            && values.imbue.is_none_or(|it| it == CRIPPLING_BLOW);
        fits.then_some(values)
    }

    fn text(mut self) -> String {
        let values = self.named().into_iter();
        let there = values.filter_map(|(name, value)| Some(format!("{name}={}", (*value)?)));
        let mut there: Vec<_> = there.collect();
        if let Some(shade) = self.shade {
            there.push(format!("{SHADE}={shade}"));
        }
        if let Some(variance) = self.tinkered_variance {
            there.push(format!("{TINKERED_VARIANCE}={variance}"));
        }
        if let Some(experience) = self.item_experience {
            there.push(format!("{ITEM_EXPERIENCE}={experience}"));
        }
        if let Some(since) = self.since_experience {
            there.push(format!("{SINCE_EXPERIENCE}={since}"));
        }
        if let Some(spells) = &self.own_spells {
            there.push(format!("{OWN_SPELLS}={}", numbers(spells)));
        }
        if let Some(description) = &self.description {
            there.push(format!("{DESCRIPTION}={description}"));
        }
        if let Some(name) = &self.name {
            there.push(format!("{NAME}={name}"));
        }
        if let Some(name) = &self.tinkerer {
            there.push(format!("{TINKERER}={name}"));
        }
        if let Some(name) = &self.imbuer {
            there.push(format!("{IMBUER}={name}"));
        }
        if let Some(spells) = &self.spells {
            let name = match spells.is_carried() {
                true => CARRIED,
                false => BY_CLOCK,
            };
            there.push(format!("{name}={}", spells.text()));
        }
        there.join(";")
    }
}

/// The same, with the text that's stored. The store only changes an item that still has
/// exactly that text, so it stays as it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    text: Arc<str>,
    values: Arc<Values>,
}

impl Own {
    /// `None` if there are no values, or if they couldn't be read again.
    pub fn new(values: Values) -> Option<Self> {
        let text = values.clone().text();
        let own = Self::parse(&text.into())?;
        (*own.values == values).then_some(own)
    }

    /// `None` if it makes no sense.
    pub fn parse(text: &Arc<str>) -> Option<Self> {
        Some(Self {
            text: text.clone(),
            values: Arc::new(Values::parse(text)?),
        })
    }

    /// The same text with other values. `None` if there are none anymore.
    pub(super) fn change(text: &Arc<str>, change: impl FnOnce(&mut Values)) -> Option<Arc<str>> {
        let Some(own) = Self::parse(text) else {
            return Some(text.clone());
        };
        let mut values = Values::clone(&own.values);
        change(&mut values);
        if values == *own.values {
            return Some(text.clone());
        }
        Some(Self::new(values)?.text)
    }

    /// The same without what changes by itself, or depends on who has the item. `None` if
    /// there's nothing else.
    pub(super) fn lasting(text: &Arc<str>) -> Option<Arc<str>> {
        Self::change(text, |values| {
            values.since = None;
            values.since_experience = None;
            values.spells = None;
        })
    }

    pub(crate) fn text(&self) -> &Arc<str> {
        &self.text
    }

    pub(crate) fn values(&self) -> &Values {
        &self.values
    }

    /// The definition as it is for this item, which has this many uses left. `None` if such
    /// items can be in stacks.
    pub(super) fn apply(&self, definition: &Definition, uses: Option<u16>) -> Option<Definition> {
        let own = &self.values;
        let hundredths = |number: Option<u32>| Some(number? as f32 / 100.0);
        // Other things with a spell to use would teach it, or be used up.
        let spell = own.spell.and_then(|it| it.try_into().ok());
        let spell = spell.filter(|_| definition.kind == ItemType::CASTER.bits());
        let is_magical = spell.is_some() || own.own_spells.is_some();
        let glow = is_magical.then_some(IconHighlight::MAGICAL.bits());
        let spells = own.own_spells.as_deref().map(numbers);
        // The class's plural and description are about something else then.
        let is_renamed = own.name.is_some();
        let max_level = own.max_level.filter(|_| definition.is_cloak());
        let units = uses.or(definition.max_uses).unwrap_or_default();
        (definition.max_stack == 1).then(|| Definition {
            name: match own.items {
                // As in retail, whatever the material is
                Some(_) if definition.name != FULL_BAG => format!("Salvage ({units})"),
                _ => match &own.name {
                    Some(name) => name.to_string(),
                    None => definition.name.clone(),
                },
            },
            value: own.value.unwrap_or(definition.value),
            burden: Self::burden_of(Some(self), definition),
            armor: own.armor.or(definition.armor),
            damage: own.damage.or(definition.damage),
            damage_variance: own
                .tinkered_variance
                .or(hundredths(own.damage_variance))
                .or(definition.damage_variance),
            damage_factor: hundredths(own.damage_factor).or(definition.damage_factor),
            weapon_time: own.weapon_time.or(definition.weapon_time),
            palette_template: own.palette.or(definition.palette_template),
            shade: own.shade.or(definition.shade),
            icon: own.icon.unwrap_or(definition.icon),
            setup_id: own.setup.unwrap_or(definition.setup_id),
            clothing_id: own.clothing.or(definition.clothing_id),
            base_palette: match own.clothing {
                Some(_) => own.base_palette,
                None => definition.base_palette,
            },
            icon_underlay: match self.has_crippling_blow() {
                true => Some(CRIPPLING_BLOW_UNDERLAY),
                false => definition.icon_underlay,
            },
            icon_overlay: max_level
                .map(cloaks::icon_overlay)
                .or(definition.icon_overlay),
            requirements: max_level
                .map(cloaks::requirements)
                .or_else(|| definition.requirements.clone()),
            mana_conversion: hundredths(own.mana_conversion).or(definition.mana_conversion),
            usable: spell.map(|_| ON_CREATURES).or(definition.usable),
            icon_effects: glow
                .map(|glow| glow | definition.icon_effects.unwrap_or(0))
                .or(definition.icon_effects),
            spell: spell.or(definition.spell),
            spells: spells.or_else(|| definition.spells.clone()),
            spellcraft: own.spellcraft.or(definition.spellcraft),
            difficulty: own.difficulty.or(definition.difficulty),
            magic_skill: own.magic_skill.or(definition.magic_skill),
            magic_skill_level: own.magic_skill_level.or(definition.magic_skill_level),
            max_mana: own.max_mana.or(definition.max_mana),
            mana_rate: own
                .mana_time
                .map(|it| 1.0 / it as f32)
                .or(definition.mana_rate),
            description: own
                .description
                .as_ref()
                .map(|it| it.to_string())
                .or_else(|| definition.description.clone().filter(|_| !is_renamed)),
            // The class's short description stays. In the captures of tailoring, the name and the
            // long description are the only texts that change.
            plural: definition.plural.clone().filter(|_| !is_renamed),
            ..definition.clone()
        })
    }

    /// What one item of this definition weighs that has these values, if it has any.
    pub(crate) fn burden_of(own: Option<&Self>, definition: &Definition) -> u32 {
        let own = own.filter(|_| definition.max_stack == 1);
        let burden = own.and_then(|own| own.values.burden);
        burden.unwrap_or(definition.burden)
    }

    /// Whether it does more damage when it hits critically.
    pub(crate) fn has_crippling_blow(&self) -> bool {
        self.values.imbue == Some(CRIPPLING_BLOW)
    }

    /// `None` for one that the client doesn't know, too.
    pub(crate) fn material(&self) -> Option<MaterialType> {
        self.values.material?.try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{
        CHAINMAIL_GIRTH, SPINE_GLAIVE, STAFF, STUDDED_LEATHER_GIRTH, by_class, temporary,
    };

    #[test]
    fn values_are_read_as_they_were_written() {
        let values = Values {
            armor: Some(150),
            attack: Some(4),
            mana: Some(0),
            tinkers: Some(1),
            palette: Some(14),
            shade: Some(0.261_146_9),
            tinkerer: Some("Ari Al'Dun".into()),
            ..Values::default()
        };
        let own = Own::new(values.clone()).unwrap();
        assert_eq!(
            &**own.text(),
            "armor=150;attack=4;mana=0;tinkers=1;palette=14;shade=0.2611469;tinkerer=Ari Al'Dun"
        );
        assert_eq!(Own::parse(own.text()).unwrap().values(), &values);
    }

    #[test]
    fn a_worn_cloak_has_what_its_wearer_had_earned() {
        let values = Values {
            max_level: Some(5),
            item_experience: Some(10),
            since_experience: Some(5_000_000_000),
            ..Values::default()
        };
        let own = Own::new(values.clone()).unwrap();
        let text = "max_level=5;item_experience=10;since_experience=5000000000";
        assert_eq!(&**own.text(), text);
        assert_eq!(Own::parse(own.text()).unwrap().values(), &values);
        let lasting = Own::lasting(own.text());
        assert_eq!(lasting.as_deref(), Some("max_level=5;item_experience=10"));
    }

    /// What's behind its icon isn't stored.
    #[test]
    fn an_imbue_shows_behind_the_icon() {
        let values = Values {
            tinkers: Some(1),
            imbue: Some(2),
            imbuer: Some("Ari".into()),
            ..Values::default()
        };
        let own = Own::new(values).unwrap();
        assert_eq!(&**own.text(), "tinkers=1;imbue=2;imbuer=Ari");
        assert!(own.has_crippling_blow());
        let glaive = &by_class(temporary())[&SPINE_GLAIVE];
        let underlay = |own: &Own| own.apply(glaive, None).unwrap().icon_underlay;
        assert_eq!(underlay(&own), Some(0x3357));
        let plain = Own::parse(&"tinkers=1".into()).unwrap();
        assert_eq!(underlay(&plain), None);
    }

    /// Tailoring does that.
    #[test]
    fn an_item_has_the_look_and_name_of_another() {
        let known = by_class(temporary());
        let [chainmail, leather] = [CHAINMAIL_GIRTH, STUDDED_LEATHER_GIRTH].map(|it| &known[&it]);
        let values = Values {
            setup: Some(0x0200_1234),
            clothing: leather.clothing_id,
            name: Some("Studded Leather Girth".into()),
            ..Values::default()
        };
        let own = Own::new(values.clone()).unwrap();
        let text = "setup=33559092;clothing=268435528;name=Studded Leather Girth";
        assert_eq!(&**own.text(), text);
        assert_eq!(Own::parse(own.text()).unwrap().values(), &values);
        let tailored = own.apply(chainmail, None).unwrap();
        let expected = Definition {
            setup_id: 0x0200_1234,
            clothing_id: leather.clothing_id,
            name: leather.name.clone(),
            ..Definition::clone(chainmail)
        };
        assert_eq!(tailored, expected);
    }

    #[test]
    fn a_weapon_has_numbers_of_its_own() {
        let values = Values {
            damage: Some(18),
            damage_variance: Some(63),
            damage_factor: Some(220),
            weapon_time: Some(33),
            ..Values::default()
        };
        let own = Own::new(values).unwrap();
        let text = "damage=18;damage_variance=63;damage_factor=220;weapon_time=33";
        assert_eq!(&**own.text(), text);
        let mut usual = Definition::clone(&by_class(temporary())[&SPINE_GLAIVE]);
        usual.damage_factor = Some(1.8);
        let numbers = |it: &Definition| {
            let factors = (it.damage_variance, it.damage_factor);
            (it.damage, factors, it.weapon_time)
        };
        let better = own.apply(&usual, None).unwrap();
        let expected = (Some(18), (Some(0.63), Some(2.2)), Some(33));
        assert_eq!(numbers(&better), expected);
        // It stays the same however often that's done, such as when its spells change.
        let tinkered = Own::parse(&"damage_variance=93;tinkered_variance=0.744".into()).unwrap();
        let once = tinkered.apply(&usual, None).unwrap();
        assert_eq!(once.damage_variance, Some(0.744));
        let twice = tinkered.apply(&once, None).unwrap();
        assert_eq!(twice.damage_variance, Some(0.744));
        let other = Own::parse(&"value=1".into()).unwrap();
        let same = other.apply(&usual, None).unwrap();
        assert_eq!(numbers(&same), numbers(&usual));
    }

    #[test]
    fn an_item_has_magic_of_its_own() {
        let known = by_class(temporary());
        let values = Values {
            spell: Some(28),
            spellcraft: Some(103),
            magic_skill: Some(34),
            magic_skill_level: Some(123),
            mana_time: Some(40),
            own_spells: Some(vec![1477, 558]),
            description: Some("Staff of Frost".into()),
            ..Values::default()
        };
        let own = Own::new(values.clone()).unwrap();
        assert_eq!(
            &**own.text(),
            "spell=28;spellcraft=103;magic_skill=34;magic_skill_level=123;mana_time=40;own_spells=1477 558;description=Staff of Frost"
        );
        assert_eq!(Own::parse(own.text()).unwrap().values(), &values);
        let staff = own.apply(&known[&STAFF], None).unwrap();
        assert_eq!(
            (staff.casts_on_others(), staff.spells()),
            (Some(28), vec![1477, 558])
        );
        assert_eq!(staff.mana_rate, Some(0.025));
        let skill = (staff.magic_skill, staff.magic_skill_level);
        assert_eq!(skill, (Some(34), Some(123)));
        // An axe can't cast, and must not teach the spell like a scroll.
        let axe = own.apply(&known[&SPINE_GLAIVE], None).unwrap();
        assert_eq!((axe.spell, axe.spells()), (None, vec![1477, 558]));
    }

    #[test]
    fn text_that_makes_no_sense_has_no_values() {
        for text in [
            "",
            "tinkerer=",
            "imbuer=",
            "imbue=2;imbue=2",
            // Critical Strike, which this version doesn't have
            "imbue=1",
            "imbue=3",
            "tinkerer=Ari;tinkerer=Bo",
            "tinkers=Ari",
            "tinkers=1;tinkers=2",
            "color=1",
            "shade=NaN",
            "spell=65536",
            "mana_time=0",
            "own_spells=",
            "own_spells=1477  558",
            "own_spells=1;own_spells=2",
            "description=",
            "name=",
            "name=Girth;name=Girth",
            "shade=1.1",
            "shade=0;shade=1",
            "since_experience=-1",
            "since_experience=1;since_experience=1",
            "tinkered_variance=1.1",
            "tinkered_variance=0;tinkered_variance=1",
            "spells=",
            "clock_spells=51,160,1,7,1800,900,36868,28",
            "spells=51,160,1,7,1800,900,36868,28,NaN",
        ] {
            assert_eq!(Own::parse(&text.into()), None, "{text}");
        }
        assert_eq!(Own::new(Values::default()), None);
    }

    /// Nobody can have such a name, but it would hide the item.
    #[test]
    fn values_that_could_not_be_read_again_are_refused() {
        for name in ["", "Ari;armor=9999"] {
            let values = Values {
                tinkerer: Some(name.into()),
                ..Values::default()
            };
            assert_eq!(Own::new(values), None, "{name}");
        }
    }
}
