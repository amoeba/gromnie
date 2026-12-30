//! What makes an item different from others of its class, such as its workmanship.
//!
//! It's stored with the item as text, such as "value=697;armor=87". Most items have none:
//! they're what their definition says. Those that do can't be in stacks.

use std::sync::Arc;

use asheron_rs::enums::MaterialType;

use super::Definition;
use super::enchanted::Enchanted;

/// These values are its own. The first eight, and those of its color, replace those of its
/// definition.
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
    /// Its color: which one of those in its clothing file, which shade of that from 0 to 1,
    /// and the icon that goes with it.
    pub palette: Option<u32>,
    pub shade: Option<f32>,
    pub icon: Option<u32>,
    /// The name of the player who did it last.
    pub tinkerer: Option<Arc<str>>,
    /// The spells that someone cast on it.
    pub spells: Option<Enchanted>,
}

/// The spells that someone cast on it have one of two names, which say whether someone carries
/// it, or their ends are by the clock: see `Enchanted`.
const CARRIED: &str = "spells";
const BY_CLOCK: &str = "clock_spells";
const TINKERER: &str = "tinkerer";
const SHADE: &str = "shade";
const TINKERED_VARIANCE: &str = "tinkered_variance";

/// The bags of salvage that NPCs give are always full. They're only called this, without the
/// number of units that all others have in their name.
const FULL_BAG: &str = "Salvage";

impl Values {
    /// Each number with the name that it has in the text.
    fn named(&mut self) -> [(&'static str, &mut Option<u32>); 17] {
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
            ("palette", &mut self.palette),
            ("icon", &mut self.icon),
        ]
    }

    /// `None` if it makes no sense, or has something that this version doesn't know.
    fn parse(text: &str) -> Option<Self> {
        let mut values = Self::default();
        for part in text.split(';') {
            let (name, number) = part.split_once('=')?;
            if name == TINKERER {
                if number.is_empty() || values.tinkerer.replace(number.into()).is_some() {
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
        Some(values)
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
        if let Some(name) = &self.tinkerer {
            there.push(format!("{TINKERER}={name}"));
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
    values: Values,
}

impl Own {
    /// `None` if there are no values, or if they couldn't be read again.
    pub fn new(values: Values) -> Option<Self> {
        let text = values.clone().text();
        let own = Self::parse(&text.into())?;
        (own.values == values).then_some(own)
    }

    pub(crate) fn parse(text: &Arc<str>) -> Option<Self> {
        Some(Self {
            text: text.clone(),
            values: Values::parse(text)?,
        })
    }

    /// The same text with other values. `None` if there are none anymore.
    pub(super) fn change(text: &Arc<str>, change: impl FnOnce(&mut Values)) -> Option<Arc<str>> {
        let Some(own) = Self::parse(text) else {
            return Some(text.clone());
        };
        let mut values = own.values.clone();
        change(&mut values);
        if values == own.values {
            return Some(text.clone());
        }
        Some(Self::new(values)?.text)
    }

    /// The same without what changes by itself, or depends on who has the item. `None` if
    /// there's nothing else.
    pub(super) fn lasting(text: &Arc<str>) -> Option<Arc<str>> {
        Self::change(text, |values| {
            values.since = None;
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
        let units = uses.or(definition.max_uses).unwrap_or_default();
        (definition.max_stack == 1).then(|| Definition {
            name: match own.items {
                // As in retail, whatever the material is
                Some(_) if definition.name != FULL_BAG => format!("Salvage ({units})"),
                _ => definition.name.clone(),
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
            ..definition.clone()
        })
    }

    /// What one item of this definition weighs that has these values, if it has any.
    pub(crate) fn burden_of(own: Option<&Self>, definition: &Definition) -> u32 {
        let own = own.filter(|_| definition.max_stack == 1);
        let burden = own.and_then(|own| own.values.burden);
        burden.unwrap_or(definition.burden)
    }

    /// `None` for one that the client doesn't know, too.
    pub(crate) fn material(&self) -> Option<MaterialType> {
        self.values.material?.try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::definitions::{SPINE_GLAIVE, by_class, temporary};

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
    fn text_that_makes_no_sense_has_no_values() {
        for text in [
            "",
            "tinkerer=",
            "tinkerer=Ari;tinkerer=Bo",
            "tinkers=Ari",
            "tinkers=1;tinkers=2",
            "color=1",
            "shade=NaN",
            "shade=1.1",
            "shade=0;shade=1",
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
