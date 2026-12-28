//! Spells that items have, which work while someone wears these.
//!
//! What's here is from retail captures of January 2017, unless it says otherwise.
//!
//! TODO: Spells that work on whoever wears the item, and using up mana while they do.

use asheron_rs::enums::{SkillId, WeenieError};

use super::Connection;
use crate::experience::CharacterStats;
use crate::items::{Item, Stack};
use crate::skills;
use crate::store::StoreError;
use crate::world::ItemSpells;

/// How much mana it takes when someone puts the item on, as in ACE too.
const START: u32 = 1;

/// Whether the spells of an item can work for this character, or why not. `None` if it has
/// none.
fn check(stack: &Stack, stats: &CharacterStats) -> Option<Result<(), WeenieError>> {
    let (mana, _) = stack.mana()?;
    if stack.definition.spells().is_empty() {
        return None;
    }
    let lore = skills::info(SkillId::ArcaneLore as u32);
    let lore = lore.map_or(0, |skill| stats.untrained_level(skill));
    Some(if lore < stack.definition.difficulty.unwrap_or(0) {
        Err(WeenieError::YourArcaneLoreIsTooLowToUseMagic)
    } else if mana == 0 {
        Err(WeenieError::ItemDoesntHaveEnoughMana)
    } else {
        Ok(())
    })
}

/// An item as it is once someone put it on, and whether its spells work then.
pub(super) struct PutOn {
    pub(super) stack: Stack,
    pub(super) works: Result<(), WeenieError>,
}

impl PutOn {
    /// `None` if it has no spells.
    pub(super) fn new(stack: &Stack, stats: &CharacterStats) -> Option<Self> {
        if let Err(error) = check(stack, stats)? {
            return Some(Self {
                stack: stack.clone(),
                works: Err(error),
            });
        }
        let stack = stack.after_using_mana(START)?;
        let works = check(&stack, stats)?;
        Some(Self { stack, works })
    }
}

impl Connection {
    /// What the spells of an item do to the item itself while they work.
    pub(super) async fn item_spells(&self, stack: &Stack) -> Result<ItemSpells, StoreError> {
        let mut found = ItemSpells::default();
        for id in stack.definition.spells() {
            let spell = self.world.spell(&*self.store, id).await?;
            let change = spell.map(|spell| spell.change());
            if let Some(change) = change.filter(|it| it.is_of_item_armor()) {
                // No item has two of these, of which only the stronger one would work.
                let points = u32::try_from(change.points).unwrap_or(0);
                found.armor = found.armor.max(points);
                found.spells.push(id);
            }
        }
        Ok(found)
    }

    /// The items whose spells work for a character that comes back with these on. That uses
    /// no mana.
    pub(super) async fn working_items(
        &self,
        items: &[Item],
        stats: &CharacterStats,
    ) -> Vec<(u32, ItemSpells)> {
        let mut working = Vec::new();
        for item in items.iter().filter(|item| item.worn_in().is_some()) {
            if !matches!(check(&item.stack, stats), Some(Ok(()))) {
                continue;
            }
            match self.item_spells(&item.stack).await {
                Ok(spells) => working.push((item.id, spells)),
                Err(err) => self.log(&format!("STORE_ERROR spells: {err}")),
            }
        }
        working
    }
}
