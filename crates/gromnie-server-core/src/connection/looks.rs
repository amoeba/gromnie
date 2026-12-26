//! What a character looks like.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use super::{Connection, log_line};
use crate::appearance::{Appearance, CharacterSetup};
use crate::items::Item;
use crate::looks::Looks;
use crate::looks::clothing::{self, Clothing, Worn};
use crate::looks::tables::{Look, LookTable};
use crate::store::Store;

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
        self.late_look = None;
        let look = self.wardrobe().load().await;
        self.show_loaded(look)
    }

    /// Show everyone near the look that was just loaded. Don't wait for anything
    /// between that and this.
    fn show_loaded(&mut self, look: Loaded) -> Vec<Vec<u8>> {
        let look = match look {
            Ok(Some(look)) => look,
            Ok(None) => {
                self.flow.look_is_outdated = false;
                return Vec::new();
            }
            Err(()) => {
                self.show_look_later();
                return Vec::new();
            }
        };
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let Some(number) = presence.and_then(|p| p.restyle(now, look.clone())) else {
            self.show_look_later();
            return Vec::new();
        };
        self.flow.look_is_outdated = false;
        let (id, _) = self.actor_identity();
        let setup = self.flow.character_setup;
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
            self.late_look = None;
        }
    }

    /// Load the look for a push if others still see an outdated one, after a swap or
    /// because the store failed. If the store fails again, a later push does this: there's
    /// one after anything that the client sends.
    pub(super) fn prepare_late_look(&mut self) {
        let is_due = (self.now_fn)() >= self.flow.next_look_at;
        if self.late_look.is_none() && self.flow.look_is_outdated && is_due && self.is_in_world() {
            let wardrobe = self.wardrobe();
            let work = async move { wardrobe.load().await };
            self.late_look = Some(LateLook(Mutex::new(Box::pin(work))));
        }
    }

    /// Show the look that a push loaded.
    pub(super) fn show_late_look(&mut self, look: Loaded) -> Vec<Vec<u8>> {
        self.late_look = None;
        match self.is_in_world() {
            true => self.show_loaded(look),
            false => Vec::new(),
        }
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

    /// The same, with what players can choose from already loaded. If the store fails
    /// to load the clothes, the look goes without them, and it's outdated.
    pub(super) async fn look_from(
        &mut self,
        table: &LookTable,
        setup: CharacterSetup,
        looks: &Looks,
    ) -> Option<Arc<Look>> {
        self.late_look = None;
        let wardrobe = Wardrobe {
            setup,
            ..self.wardrobe()
        };
        let clothes = wardrobe.load_clothes(table, looks).await;
        self.flow.look_is_outdated = clothes.is_err();
        wardrobe.combine(table, looks, &clothes.unwrap_or_default())
    }

    /// What someone with this heritage and gender can choose from. `None` if the
    /// operator didn't import that, and an error if the store failed.
    pub(super) async fn load_look_table(
        &self,
        setup: CharacterSetup,
    ) -> Result<Option<LookTable>, ()> {
        let wardrobe = Wardrobe {
            setup,
            ..self.wardrobe()
        };
        wardrobe.load_table().await
    }

    fn wardrobe(&self) -> Wardrobe {
        let (id, _) = self.actor_identity();
        Wardrobe {
            store: self.store.clone(),
            log: self.log_fn.clone(),
            id,
            setup: self.flow.character_setup,
            clothes: self.flow.clothes.clone(),
        }
    }
}

/// A look, `None` if the character has none that can be shown, or an error if the
/// store failed.
pub(super) type Loaded = Result<Option<Arc<Look>>, ()>;

/// Loads a look for a push. Hosts often stop waiting for a push and start again,
/// which mustn't start this again: a slow store would never get it done. Whatever
/// changes the look or the clothes has to drop this.
pub(super) struct LateLook(
    /// The mutex is only there because connections have to be `Sync`.
    Mutex<Pin<Box<dyn Future<Output = Loaded> + Send>>>,
);

impl LateLook {
    /// It's safe to cancel this and call it again, until it finishes.
    pub(super) async fn load(&mut self) -> Loaded {
        let work = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        work.await
    }
}

/// What it takes to load the look of a character. This doesn't borrow the connection.
struct Wardrobe {
    store: Arc<dyn Store>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
    id: u32,
    setup: CharacterSetup,
    clothes: Vec<Worn>,
}

impl Wardrobe {
    /// The look that's stored, with the clothes.
    async fn load(&self) -> Loaded {
        let id = self.id;
        let stats = self.store.get_stats(id).await.map_err(|err| {
            log_line(&*self.log, &format!("STORE_ERROR get_stats({id}): {err}"));
        })?;
        let table = self.load_table().await?;
        let looks = stats.and_then(|stats| stats.looks);
        let (Some(table), Some(looks)) = (table, looks) else {
            return Ok(None);
        };
        let clothes = self.load_clothes(&table, &looks).await?;
        Ok(self.combine(&table, &looks, &clothes))
    }

    async fn load_table(&self) -> Result<Option<LookTable>, ()> {
        let (heritage, gender) = (self.setup.heritage_group, self.setup.gender);
        let table = self.store.look_table(heritage, gender).await;
        table.map_err(|err| {
            let line = format!("STORE_ERROR look_table({heritage}, {gender}): {err}");
            log_line(&*self.log, &line);
        })
    }

    /// What the character wears, in the order that it's put on, or an error if the
    /// store failed. It goes without what the operator's import doesn't have: that's
    /// no error, as trying again would show everyone the same look whenever the
    /// player moves an item.
    async fn load_clothes(
        &self,
        table: &LookTable,
        looks: &Looks,
    ) -> Result<Vec<(Worn, Clothing)>, ()> {
        let worn = clothing::dress(table.outfit(looks), &self.clothes);
        if worn.is_empty() {
            return Ok(Vec::new());
        }
        let ids = worn.iter().map(|worn| worn.clothing_id).collect();
        let clothing = self.store.clothing(ids).await.map_err(|err| {
            log_line(&*self.log, &format!("STORE_ERROR clothing: {err}"));
        })?;
        let clothes = worn.into_iter();
        Ok(clothes
            .filter_map(|worn| Some((worn, clothing.get(&worn.clothing_id)?.clone())))
            .collect())
    }

    fn combine(
        &self,
        table: &LookTable,
        looks: &Looks,
        clothes: &[(Worn, Clothing)],
    ) -> Option<Arc<Look>> {
        let look = table.look(looks, self.setup, clothes);
        if look.is_none() {
            let line = format!("character {} has a look that nobody can choose", self.id);
            log_line(&*self.log, &line);
        }
        look.map(Arc::new)
    }
}
