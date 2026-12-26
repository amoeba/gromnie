//! What a character looks like.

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
        let table = self.load_look_table(setup).await.ok()??;
        self.look_from(&table, setup, looks).await
    }

    /// The same, with what players can choose from already loaded.
    pub(super) async fn look_from(
        &self,
        table: &LookTable,
        setup: CharacterSetup,
        looks: &Looks,
    ) -> Option<Arc<Look>> {
        let clothes = self.load_clothes(table, looks).await;
        let look = table.look(looks, setup, &clothes);
        if look.is_none() {
            let (id, _) = self.actor_identity();
            self.log(&format!("character {id} has a look that nobody can choose"));
        }
        look.map(Arc::new)
    }

    /// What someone with this heritage and gender can choose from. `None` if the
    /// operator didn't import that, and an error if the store failed.
    pub(super) async fn load_look_table(
        &self,
        setup: CharacterSetup,
    ) -> Result<Option<LookTable>, ()> {
        let (heritage, gender) = (setup.heritage_group, setup.gender);
        let table = self.store.look_table(heritage, gender).await;
        table.map_err(|err| {
            self.log(&format!(
                "STORE_ERROR look_table({heritage}, {gender}): {err}"
            ));
        })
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
