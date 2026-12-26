//! What a character looks like when it enters the world.

use std::sync::Arc;

use super::Connection;
use crate::appearance::CharacterSetup;
use crate::looks::Looks;
use crate::looks::clothing::{Clothing, Worn};
use crate::looks::tables::{Look, LookTable};

impl Connection {
    /// The look that the player chose, with the clothes. `None` if they didn't, if nobody can
    /// choose it, or if the operator didn't import what players can choose from.
    /// None of these keep anyone out of the world.
    pub(super) async fn load_look(
        &self,
        setup: CharacterSetup,
        looks: Option<&Looks>,
    ) -> Option<Arc<Look>> {
        let looks = looks?;
        let (heritage, gender) = (setup.heritage_group, setup.gender);
        let table = self.store.look_table(heritage, gender).await;
        let table = table.unwrap_or_else(|err| {
            self.log(&format!(
                "STORE_ERROR look_table({heritage}, {gender}): {err}"
            ));
            None
        })?;
        let clothes = self.load_clothes(&table, looks).await;
        let look = table.look(looks, setup.setup_id, &clothes);
        if look.is_none() {
            let (id, _) = self.actor_identity();
            self.log(&format!("character {id} has a look that nobody can choose"));
        }
        look.map(Arc::new)
    }

    /// What the character wears, in the order that it's put on. It goes without
    /// what can't be loaded.
    async fn load_clothes(&self, table: &LookTable, looks: &Looks) -> Vec<(Worn, Clothing)> {
        let worn = table.outfit(looks);
        if worn.is_empty() {
            return Vec::new();
        }
        let ids = worn.iter().map(|worn| worn.clothing_id).collect();
        let clothing = self.store.clothing(ids).await.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR clothing: {err}"));
            Default::default()
        });
        let clothes = worn.into_iter();
        clothes
            .filter_map(|worn| Some((worn, clothing.get(&worn.clothing_id)?.clone())))
            .collect()
    }
}
