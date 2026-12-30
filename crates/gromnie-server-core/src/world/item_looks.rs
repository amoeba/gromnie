//! What items look like by themselves: in a hand, on the ground, on a hook, or in a pack. And
//! some chests, which have such a file too.
//!
//! The store has that if the operator imported it. The world reads it once, so what's
//! imported again later needs a restart.

use std::sync::OnceLock;

use asheron_rs::types::ObjDesc;

use super::World;
use crate::fixtures::Fixture;
use crate::items::definitions::{Definition, clothing_ids};
use crate::looks::clothing::{Clothing, ClothingTables};
use crate::store::{Store, StoreError};

/// The files that items have, by ID, once there are any.
#[derive(Default)]
pub(super) struct ItemLooks(OnceLock<ClothingTables>);

impl ItemLooks {
    /// `None` if nobody imported them, as far as the world knows.
    pub(super) fn tables(&self) -> Option<&ClothingTables> {
        self.0.get()
    }
}

impl World {
    /// Find out what items look like, unless the world knows that already. If nobody imported
    /// that yet, this tries again each time.
    pub(crate) async fn load_item_looks(&self, store: &dyn Store) -> Result<(), StoreError> {
        let looks = &self.item_looks.0;
        if looks.get().is_some() {
            return Ok(());
        }
        let found = store.clothing(clothing_ids().into_iter().collect()).await?;
        if !found.is_empty() {
            // Someone else may have been faster, with the same.
            looks.get_or_init(|| found);
        }
        Ok(())
    }

    /// How an item looks different from its setup. `None` if it doesn't, or if that wasn't
    /// imported.
    pub(crate) fn item_look(&self, item: &Definition) -> Option<ObjDesc> {
        self.clothing_look(item)?.describe(item)
    }

    /// The clothing file of an item, with all of its colors. `None` if it has none, or if that
    /// wasn't imported.
    pub(crate) fn clothing_look(&self, item: &Definition) -> Option<&Clothing> {
        self.item_looks.0.get()?.get(&item.clothing_id?)
    }

    /// The same for what stands in the world.
    pub(crate) fn fixture_look(&self, fixture: &Fixture) -> Option<ObjDesc> {
        let look = self.item_looks.0.get()?.get(&fixture.clothing_id?)?;
        look.describe_setup(fixture.setup)
    }
}
