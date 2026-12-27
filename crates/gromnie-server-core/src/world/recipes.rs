//! The recipes that the world knows.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use tokio::sync::OnceCell;

use super::{Presence, World};
use crate::items::definitions::by_class;
use crate::recipes::{Recipe, Recipes};
use crate::store::{Store, StoreError};

/// All recipes. They're loaded once, and don't change after that.
///
/// A panic can't leave this half set, so it's fine to use after one.
#[derive(Default)]
pub(super) struct Cookbook(AssertUnwindSafe<OnceCell<Recipes>>);

impl World {
    /// What using an item of the first class on one of the second makes, if there's a
    /// recipe. Loads the recipes unless the world has them already. Also returns
    /// what's wrong with those that are left out, as lines for the log.
    pub(crate) async fn recipe(
        &self,
        store: &dyn Store,
        classes: (u32, u32),
    ) -> Result<(Option<Arc<Recipe>>, Vec<String>), StoreError> {
        let mut problems = Vec::new();
        let load = async {
            let records = store.recipes().await?;
            let classes = records.iter();
            let mut classes: Vec<u32> = classes
                .flat_map(|record| [record.source, record.target, record.result])
                .collect();
            classes.sort_unstable();
            classes.dedup();
            let definitions = by_class(store.item_definitions(&classes).await?);
            let mut recipes = Recipes::new();
            for record in records {
                let (source, target) = (record.source, record.target);
                match record.recipe(&definitions) {
                    Some(recipe) => {
                        recipes.insert((source, target), Arc::new(recipe));
                    }
                    None => problems.push(format!("UNUSABLE_RECIPE {source} on {target}")),
                }
            }
            Ok(recipes)
        };
        let recipes = self.recipes.0.get_or_try_init(|| load).await?;
        Ok((recipes.get(&classes).cloned(), problems))
    }
}

impl Presence {
    /// Set whether the player sees the chance before crafting something that can fail.
    /// Returns whether it was still theirs to change.
    pub(crate) fn show_chance(&self, on: bool) -> bool {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|state| state.sessions.get_mut(&self.character));
        session.map(|session| session.shows_chance = on).is_some()
    }

    pub(crate) fn shows_chance(&self) -> bool {
        let state = self.world();
        let session = state
            .as_ref()
            .and_then(|state| state.sessions.get(&self.character));
        session.is_some_and(|session| session.shows_chance)
    }
}
