//! What a character looks like.

use std::sync::Arc;

use super::Connection;
use crate::appearance::{Appearance, CharacterSetup};
use crate::experience::CharacterStats;
use crate::items::{Item, NewItem};
use crate::looks::ChosenClothes;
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
        self.flow.wardrobe.hides_cloak = !stats.client_options.shows_cloak();
        let table = match &looks {
            Some(_) => {
                let table = self.load_look_table(setup).await?;
                if table.is_some() {
                    self.load_clothing(&clothes).await?;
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

    /// The clothes that a new character wears, in the colors that the player chose. It goes
    /// without those that nobody can choose. It's an error if the store failed.
    pub(super) async fn new_clothes(
        &self,
        setup: CharacterSetup,
        chosen: &ChosenClothes,
    ) -> Result<Vec<NewItem>, ()> {
        let Some(table) = self.load_look_table(setup).await? else {
            self.log("No clothes for the new character: this server has no looks");
            return Ok(Vec::new());
        };
        let clothes = table.clothes(chosen);
        let classes: Vec<u32> = clothes.iter().map(|it| it.class).collect();
        let definitions = self.store.item_definitions(&classes).await;
        let definitions = definitions.map_err(|err| {
            self.log(&format!("STORE_ERROR item_definitions: {err}"));
        })?;
        let ids = definitions.iter().filter_map(|it| it.clothing_id).collect();
        let looks = self.store.clothing(ids).await.map_err(|err| {
            self.log(&format!("STORE_ERROR clothing: {err}"));
        })?;
        let items = clothes.iter().filter_map(|garment| {
            let definition = definitions.iter().find(|it| it.class == garment.class)?;
            garment.item(definition, &looks)
        });
        Ok(items.collect())
    }

    /// Load what `clothes` look like, unless that's known. It's an error if the store
    /// failed.
    pub(super) async fn load_clothing(&mut self, clothes: &[Worn]) -> Result<(), ()> {
        let missing = self.flow.wardrobe.missing(clothes);
        if missing.is_empty() {
            return Ok(());
        }
        let found = self.store.clothing(missing.clone()).await.map_err(|err| {
            self.log(&format!("STORE_ERROR clothing: {err}"));
        })?;
        self.flow.wardrobe.add(&missing, found);
        Ok(())
    }

    /// The character is about to have these `items`. Load what the clothes among
    /// them that it wears look like. If the store fails, it can't wear them.
    pub(super) async fn prepare_clothes(&mut self, items: &[Item]) -> Result<(), ()> {
        let wardrobe = &self.flow.wardrobe;
        if wardrobe.looks.is_none() || wardrobe.table.is_none() {
            return Ok(());
        }
        self.load_clothing(&worn_clothes(items)).await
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

    /// Show or hide the helmet and the cloak, for everyone near. `None` leaves one as it is.
    /// Returns what the client is told. In the captures from four servers, clients were told their
    /// look all 45 times they changed the first. For the second, it was 48 of 50 times on all
    /// nine: of the other two, one was while entering the world.
    pub(super) fn show_covers(&mut self, helm: Option<bool>, cloak: Option<bool>) -> Vec<Vec<u8>> {
        let wardrobe = &mut self.flow.wardrobe;
        let before = (wardrobe.hides_helm, wardrobe.hides_cloak);
        let hides = (
            helm.map_or(before.0, |on| !on),
            cloak.map_or(before.1, |on| !on),
        );
        if hides == before {
            return Vec::new();
        }
        (wardrobe.hides_helm, wardrobe.hides_cloak) = hides;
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
