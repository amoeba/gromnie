//! What a character looks like.

use std::sync::Arc;

use super::Connection;
use crate::appearance::{Appearance, CharacterSetup};
use crate::items::Item;
use crate::looks::Looks;
use crate::looks::clothing::{self, Clothing, Worn};
use crate::looks::tables::{Look, LookTable};

/// How long to wait before showing the look after a swap again, in seconds, if the
/// store failed.
const RETRY_DELAY: f64 = 10.0;

impl Connection {
    /// What the character carries and wears is different now. If that changes its
    /// clothes, show that to everyone near. Returns what the client is told.
    pub(super) async fn change_clothes(&mut self, items: &[Item]) -> Vec<Vec<u8>> {
        let clothes = clothing::worn_clothes(items);
        if clothes == self.flow.clothes && !self.flow.look_is_outdated {
            return Vec::new();
        }
        self.flow.clothes = clothes;
        // If the store fails, the next change to what the player has tries again.
        self.flow.look_is_outdated = true;
        self.show_clothes(true).await
    }

    /// Show everyone near the clothes that the character has on. If the store fails to
    /// load what they look like, `without_clothes` is whether to show the look
    /// without them.
    async fn show_clothes(&mut self, without_clothes: bool) -> Vec<Vec<u8>> {
        let (id, _) = self.actor_identity();
        let looks = match self.store.get_stats(id).await {
            Ok(stats) => stats.and_then(|stats| stats.looks),
            Err(err) => {
                self.log(&format!("STORE_ERROR get_stats({id}): {err}"));
                return Vec::new();
            }
        };
        let setup = self.flow.character_setup;
        let Ok(table) = self.load_look_table(setup).await else {
            return Vec::new();
        };
        let look = match (table, looks) {
            (Some(table), Some(looks)) => self.look_from(&table, setup, &looks).await,
            _ => {
                self.flow.look_is_outdated = false;
                None
            }
        };
        let Some(look) = look else {
            return Vec::new();
        };
        if self.flow.look_is_outdated && !without_clothes {
            return Vec::new();
        }
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let Some(number) = presence.and_then(|p| p.restyle(now, look.clone())) else {
            self.flow.look_is_outdated = true;
            return Vec::new();
        };
        let look = Some(look);
        self.build_look(id, &Appearance { setup, look }, number)
    }

    /// A swap took this. The next push shows the look without it, as nothing can wait
    /// for the store when the client is told about the swap.
    pub(super) fn shed(&mut self, item: &Item) {
        let shed = clothing::worn_clothes(std::slice::from_ref(item));
        let clothes = &mut self.flow.clothes;
        if let Some(index) = clothes.iter().position(|worn| shed.contains(worn)) {
            clothes.remove(index);
            self.flow.look_is_outdated = true;
            self.flow.show_shed_clothes_at = Some(0.0);
        }
    }

    /// Show the look after a swap took clothes, unless something else did that
    /// already. If this is cancelled, the next call starts again. If the store fails,
    /// a later call does: there's one after anything that the client sends.
    pub(super) async fn show_shed_clothes(&mut self) -> Vec<Vec<u8>> {
        let Some(at) = self.flow.show_shed_clothes_at else {
            return Vec::new();
        };
        let mut outputs = Vec::new();
        if self.flow.look_is_outdated && self.is_in_world() {
            if (self.now_fn)() < at {
                return outputs;
            }
            outputs = self.show_clothes(false).await;
        }
        let retry = self.flow.look_is_outdated && self.is_in_world();
        self.flow.show_shed_clothes_at = retry.then(|| (self.now_fn)() + RETRY_DELAY);
        outputs
    }

    /// The look that the player chose, with the clothes. `None` if they didn't, if nobody can
    /// choose it, or if the operator didn't import what players can choose from.
    /// None of these keep anyone out of the world.
    pub(super) async fn load_look(
        &mut self,
        setup: CharacterSetup,
        looks: Option<&Looks>,
    ) -> Option<Arc<Look>> {
        let looks = looks?;
        let table = self.load_look_table(setup).await.ok()??;
        self.look_from(&table, setup, looks).await
    }

    /// The same, with what players can choose from already loaded.
    pub(super) async fn look_from(
        &mut self,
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
    /// what can't be loaded. If the store failed, the look stays outdated then, but
    /// not if the operator's import doesn't have the clothes: trying again would
    /// show everyone the same look whenever the player moves an item. Don't wait
    /// for anything between this and showing the look.
    async fn load_clothes(&mut self, table: &LookTable, looks: &Looks) -> Vec<(Worn, Clothing)> {
        let worn = clothing::dress(table.outfit(looks), &self.flow.clothes);
        if worn.is_empty() {
            self.flow.look_is_outdated = false;
            return Vec::new();
        }
        let ids = worn.iter().map(|worn| worn.clothing_id).collect();
        let clothing = self.store.clothing(ids).await;
        self.flow.look_is_outdated = clothing.is_err();
        let clothing = clothing.unwrap_or_else(|err| {
            self.log(&format!("STORE_ERROR clothing: {err}"));
            Default::default()
        });
        let clothes = worn.into_iter();
        clothes
            .filter_map(|worn| Some((worn, clothing.get(&worn.clothing_id)?.clone())))
            .collect()
    }
}
