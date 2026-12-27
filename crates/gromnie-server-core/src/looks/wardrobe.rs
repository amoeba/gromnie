//! What it takes to know what a character looks like, whatever happens to its clothes.

use std::collections::BTreeMap;
use std::sync::Arc;

use asheron_rs::enums::CoverageMask;

use super::Looks;
use super::clothing::{Clothing, ClothingTables, Worn, dress};
use super::tables::{Look, LookTable};
use crate::appearance::CharacterSetup;

/// What a character in the world wears, and everything that its look needs. All of
/// that is loaded before something changes, so that the look can always change along
/// with it, even if the store fails or someone else took the clothes.
#[derive(Default)]
pub(crate) struct Wardrobe {
    /// What the player chose.
    pub(crate) looks: Option<Looks>,
    /// What they could choose from, if the operator imported that.
    pub(crate) table: Option<LookTable>,
    /// What the character wears, apart from the clothes that the player chose.
    pub(crate) clothes: Vec<Worn>,
    /// The player doesn't want anyone to see what's on the character's head.
    pub(crate) hides_helm: bool,
    /// The clothing that was loaded, by ID. It's `None` if the operator didn't import
    /// it. There's never more than there are kinds of items and choices.
    clothing: BTreeMap<u32, Option<Clothing>>,
}

impl Wardrobe {
    /// The clothing to load before the character can wear `clothes` with these
    /// `looks`, or take any of them off.
    pub(crate) fn missing(&self, looks: &Looks, table: &LookTable, clothes: &[Worn]) -> Vec<u32> {
        let outfit = table.outfit(looks);
        let ids = outfit.iter().chain(clothes).map(|worn| worn.clothing_id);
        let mut ids: Vec<u32> = ids.filter(|id| !self.clothing.contains_key(id)).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// The store was asked for `ids`, and `found` these.
    pub(crate) fn add(&mut self, ids: &[u32], mut found: ClothingTables) {
        let clothing = ids.iter().map(|id| (*id, found.remove(id)));
        self.clothing.extend(clothing);
    }

    /// What the character looks like in its clothes. `None` if the player didn't
    /// choose anything, if nobody can choose that, or if the operator didn't import
    /// what players can choose from. It goes without clothes that weren't imported.
    pub(crate) fn look(&self, setup: CharacterSetup) -> Option<Arc<Look>> {
        let (looks, table) = (self.looks.as_ref()?, self.table.as_ref()?);
        let worn = dress(table.outfit(looks), &self.clothes).into_iter();
        // Hoods that belong to something bigger stay, as in ACE (`CalculateObjDesc`).
        let is_hidden = |worn: &Worn| self.hides_helm && worn.coverage == CoverageMask::HEAD;
        let worn: Vec<_> = worn
            .filter(|worn| !is_hidden(worn))
            .filter_map(|worn| Some((worn, self.clothing.get(&worn.clothing_id)?.as_ref()?)))
            .collect();
        table.look(looks, setup, &worn).map(Arc::new)
    }
}
