//! What a character looks like.

use std::sync::Arc;

use super::Connection;
use crate::appearance::{Appearance, CharacterSetup};
use crate::experience::CharacterStats;
use crate::items::Item;
use crate::looks::Looks;
use crate::looks::clothing::{Worn, worn_clothes};
use crate::looks::tables::{Look, LookTable};
use crate::looks::wardrobe::Wardrobe;

impl Connection {
    /// Load everything that the look of a character needs who enters the world with
    /// these stats and items. Returns the look, `None` if there's none to show, which keeps
    /// nobody out of the world, or an error if the store failed.
    pub(super) async fn load_look(
        &mut self,
        stats: &CharacterStats,
        items: &[Item],
    ) -> Result<Option<Arc<Look>>, ()> {
        let setup = self.flow.character_setup;
        let looks = stats.looks.clone();
        let clothes = worn_clothes(items);
        self.flow.wardrobe = Wardrobe::default();
        self.flow.wardrobe.hides_helm = !stats.client_options.shows_helm();
        let table = match &looks {
            Some(looks) => {
                let table = self.load_look_table(setup).await?;
                if let Some(table) = &table {
                    self.load_clothing(looks, table, &clothes).await?;
                }
                table
            }
            None => None,
        };
        let wardrobe = &mut self.flow.wardrobe;
        (wardrobe.looks, wardrobe.table, wardrobe.clothes) = (looks, table, clothes);
        let look = wardrobe.look(setup);
        if look.is_none() && wardrobe.looks.is_some() && wardrobe.table.is_some() {
            let (id, _) = self.actor_identity();
            self.log(&format!("character {id} has a look that nobody can choose"));
        }
        Ok(look)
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

    /// Load what `clothes` look like, along with the clothes in `looks`, unless
    /// that's known. It's an error if the store failed.
    pub(super) async fn load_clothing(
        &mut self,
        looks: &Looks,
        table: &LookTable,
        clothes: &[Worn],
    ) -> Result<(), ()> {
        let missing = self.flow.wardrobe.missing(looks, table, clothes);
        self.load_missing(missing).await
    }

    /// The character is about to have these `items`. Load what the clothes among
    /// them that it wears look like. If the store fails, it can't wear them.
    pub(super) async fn prepare_clothes(&mut self, items: &[Item]) -> Result<(), ()> {
        let wardrobe = &self.flow.wardrobe;
        let (Some(looks), Some(table)) = (&wardrobe.looks, &wardrobe.table) else {
            return Ok(());
        };
        let missing = wardrobe.missing(looks, table, &worn_clothes(items));
        self.load_missing(missing).await
    }

    async fn load_missing(&mut self, missing: Vec<u32>) -> Result<(), ()> {
        if missing.is_empty() {
            return Ok(());
        }
        let found = self.store.clothing(missing.clone()).await.map_err(|err| {
            self.log(&format!("STORE_ERROR clothing: {err}"));
        })?;
        self.flow.wardrobe.add(&missing, found);
        Ok(())
    }

    /// A swap took this. Whoever tells the client also has to show the new look.
    pub(super) fn shed(&mut self, item: &Item) {
        let shed = worn_clothes(std::slice::from_ref(item));
        let clothes = &mut self.flow.wardrobe.clothes;
        if let Some(index) = clothes.iter().position(|worn| shed.contains(worn)) {
            clothes.remove(index);
        }
    }

    /// Show everyone near what the character wears now, unless that's still what it
    /// wore `before`. Returns what the client is told.
    pub(super) fn show_clothes(&mut self, before: &[Worn]) -> Vec<Vec<u8>> {
        match self.flow.wardrobe.clothes == before {
            true => Vec::new(),
            false => self.show_look(),
        }
    }

    /// Show or hide the helmet, for everyone near. Returns what the client is told. In the
    /// captures from four servers, clients were told their look all 45 times they changed
    /// this.
    pub(super) fn show_helm(&mut self, on: bool) -> Vec<Vec<u8>> {
        if self.flow.wardrobe.hides_helm != on {
            return Vec::new();
        }
        self.flow.wardrobe.hides_helm = !on;
        self.show_look()
    }

    fn show_look(&mut self) -> Vec<Vec<u8>> {
        let setup = self.flow.character_setup;
        let look = self.flow.wardrobe.look(setup);
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let restyled = look.and_then(|look| Some((presence?.restyle(now, look.clone())?, look)));
        // If a swap took clothes, the look comes with the news of that.
        let Some((number, look)) = restyled else {
            return Vec::new();
        };
        let (id, _) = self.actor_identity();
        let look = Some(look);
        self.build_look(id, &Appearance { setup, look }, number)
    }
}
