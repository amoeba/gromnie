//! What a character looks like.

use std::sync::Arc;

use super::Connection;
use crate::appearance::{Appearance, CharacterSetup};
use crate::items::Item;
use crate::looks::Looks;
use crate::looks::clothing::{self, Clothing, Worn};
use crate::looks::tables::{Look, LookTable};

/// How long to wait before trying to show a look again, in seconds.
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
        self.flow.look_is_outdated = true;
        self.show_clothes().await
    }

    /// Show everyone near the clothes that the character has on. If the store fails,
    /// they keep seeing the old look, and a push tries again.
    async fn show_clothes(&mut self) -> Vec<Vec<u8>> {
        let outputs = self.try_to_show_clothes().await;
        if self.flow.look_is_outdated {
            self.show_look_later();
        }
        outputs
    }

    async fn try_to_show_clothes(&mut self) -> Vec<Vec<u8>> {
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
        if self.flow.look_is_outdated {
            return Vec::new();
        }
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let Some(number) = presence.and_then(|p| p.restyle(now, look.clone())) else {
            self.flow.look_is_outdated = true;
            return Vec::new();
        };
        let look = Some(look);
        let appearance = Appearance { setup, look };
        let mut outputs = Vec::new();
        if std::mem::take(&mut self.flow.has_no_look) {
            outputs = self.build_motion_table(&appearance);
        }
        outputs.extend(self.build_look(id, &appearance, number));
        outputs
    }

    /// A swap took this. The next push shows the look without it, as nothing can wait
    /// for the store when the client is told about the swap.
    pub(super) fn shed(&mut self, item: &Item) {
        let shed = clothing::worn_clothes(std::slice::from_ref(item));
        let clothes = &mut self.flow.clothes;
        if let Some(index) = clothes.iter().position(|worn| shed.contains(worn)) {
            clothes.remove(index);
            self.flow.look_is_outdated = true;
            self.flow.next_look_at = 0.0;
        }
    }

    /// Show the look if others still see an outdated one, after a swap or because the
    /// store failed. If this is cancelled, the next call starts again. If the store
    /// fails, a later call does: there's one after anything that the client sends.
    pub(super) async fn show_late_clothes(&mut self) -> Vec<Vec<u8>> {
        let is_due = (self.now_fn)() >= self.flow.next_look_at;
        if !(self.flow.look_is_outdated && is_due && self.is_in_world()) {
            return Vec::new();
        }
        self.show_clothes().await
    }

    /// The look couldn't be shown now, so a push shows it later.
    pub(super) fn show_look_later(&mut self) {
        self.flow.look_is_outdated = true;
        self.flow.next_look_at = (self.now_fn)() + RETRY_DELAY;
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
        let Ok(table) = self.load_look_table(setup).await else {
            // A push shows it once the store works again.
            self.flow.look_is_outdated = true;
            self.flow.has_no_look = true;
            return None;
        };
        let table = table?;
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
