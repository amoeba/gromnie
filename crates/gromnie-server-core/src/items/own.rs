//! What makes an item different from others of its class, such as its workmanship.
//!
//! It's stored with the item as text, such as "value=697;armor=87". Most items have none:
//! they're what their definition says. Those that do can't be in stacks.

use std::sync::Arc;

use asheron_rs::enums::MaterialType;

use super::Definition;

/// These values are its own. The first three replace those of its definition.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Values {
    pub value: Option<u32>,
    pub armor: Option<u32>,
    pub damage: Option<u32>,
    /// `MaterialType`
    pub material: Option<u32>,
    pub workmanship: Option<u32>,
}

impl Values {
    /// Each with the name that it has in the text.
    fn named(&mut self) -> [(&'static str, &mut Option<u32>); 5] {
        [
            ("value", &mut self.value),
            ("armor", &mut self.armor),
            ("damage", &mut self.damage),
            ("material", &mut self.material),
            ("workmanship", &mut self.workmanship),
        ]
    }

    /// `None` if it makes no sense, or has something that this version doesn't know.
    fn parse(text: &str) -> Option<Self> {
        let mut values = Self::default();
        for part in text.split(';') {
            let (name, number) = part.split_once('=')?;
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
        there.collect::<Vec<_>>().join(";")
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
    /// `None` if there are no values.
    pub fn new(values: Values) -> Option<Self> {
        (values != Values::default()).then(|| Self {
            text: values.text().into(),
            values,
        })
    }

    pub(super) fn parse(text: &Arc<str>) -> Option<Self> {
        Some(Self {
            text: text.clone(),
            values: Values::parse(text)?,
        })
    }

    pub(super) fn text(&self) -> &Arc<str> {
        &self.text
    }

    pub(crate) fn values(&self) -> &Values {
        &self.values
    }

    /// The definition as it is for this item. `None` if such items can be in stacks.
    pub(super) fn apply(&self, definition: &Definition) -> Option<Definition> {
        let own = &self.values;
        (definition.max_stack == 1).then(|| Definition {
            value: own.value.unwrap_or(definition.value),
            armor: own.armor.or(definition.armor),
            damage: own.damage.or(definition.damage),
            ..definition.clone()
        })
    }

    /// `None` for one that the client doesn't know, too.
    pub(crate) fn material(&self) -> Option<MaterialType> {
        self.values.material?.try_into().ok()
    }
}
