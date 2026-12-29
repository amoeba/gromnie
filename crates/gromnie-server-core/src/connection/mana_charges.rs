//! Filling up the mana of items with a mana charge, and what players hear about empty mana stones.
//!
//! The texts and their order are from retail captures of January 2017, unless it says otherwise.

use asheron_rs::enums::{PropertyInt, WeenieError};

use super::Connection;
use crate::items::mana::share;
use crate::items::moves::Inventory;
use crate::items::{Item, grouped, is_item_id};

/// Who or what the player uses a charge on.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// Everything that they wear
    Own,
    Item(u32),
}

/// What the player reads when they use any mana stone on an item that never has mana. In the
/// captures, it says this for all kinds of stones, 11 times for empty ones.
const NOT_ON_THAT: &str = "You can't use a Mana Stone on that!";

/// How much mana an item has, and how much it can have.
fn mana(item: &Item) -> (u32, u32) {
    item.stack.mana().unwrap_or_default()
}

/// What the player reads when they give this much to these items, which still lack some then.
fn describe(charge: u32, target: Target, names: &[&str], lacks: u32) -> String {
    // It's the whole charge, even if the items can't take all of it.
    let gives = format!(
        "The Mana Stone gives {} points of mana to the",
        grouped(charge.into())
    );
    let names = names.join(", ");
    match (target, lacks) {
        (Target::Item(_), _) => format!("{gives} {names}."),
        (Target::Own, 0) => {
            format!("{gives} following items: {names}\nYour items are fully charged.")
        }
        (Target::Own, lacks) => format!(
            "{gives} following items: {names}\nYou need {} more mana to fully charge your items.",
            grouped(lacks.into())
        ),
    }
}

impl Connection {
    /// Use a mana charge or an empty mana stone on the player or on an item. `None` if it's neither,
    /// if the player doesn't have it, or if retail's answer isn't here. As in ACE, they can do that
    /// while they fight.
    pub(super) async fn use_mana_stone(&mut self, stone: u32, on: u32) -> Option<Vec<Vec<u8>>> {
        if !self.has_character() || !is_item_id(stone) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        // Whoever uses something else finds out about a failure there.
        let inventory = self.load_items(character_id).await?;
        let used = &inventory.carried(stone).ok()?.stack;
        let charge = used.charge();
        if charge.is_none() && !used.is_empty_stone() {
            return None;
        }
        if self.is_busy() {
            // Retail said so in 100 of 100 cases, and that it's done.
            let mut outputs = self.build_error(WeenieError::YoureTooBusy);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Some(outputs);
        }
        let target = match on == character_id {
            true => Target::Own,
            false => Target::Item(on),
        };
        let Some(gives) = charge else {
            return self.use_empty_stone(&inventory, stone, target);
        };
        let filled = self.fill(stone, gives, target).await;
        Some(filled.unwrap_or_else(|reason| self.build_use_done(reason)))
    }

    /// `None` if it's used on something that has mana, or that the player doesn't have.
    ///
    /// TODO: In retail, it took the mana of an item that had some, which destroyed the item. Here,
    /// that's answered like any two items that don't go together.
    fn use_empty_stone(
        &mut self,
        inventory: &Inventory,
        stone: u32,
        target: Target,
    ) -> Option<Vec<Vec<u8>>> {
        if self.is_traded(stone) || matches!(target, Target::Item(id) if self.is_traded(id)) {
            return Some(self.build_use_done(WeenieError::TradeItemBeingTraded));
        }
        // In the captures, it said this 11 times about the player, and once about an item.
        const NO_MANA: &str = "That item has no Mana to drain.";
        let text = match target {
            Target::Own => NO_MANA,
            Target::Item(id) => match inventory.carried(id).ok()?.stack.mana() {
                None => NOT_ON_THAT,
                Some((0, _)) => NO_MANA,
                Some(_) => return None,
            },
        };
        let mut outputs = self.build_textbox_string(text);
        outputs.extend(self.build_use_done(WeenieError::None));
        Some(outputs)
    }

    async fn fill(
        &mut self,
        charge: u32,
        gives: u32,
        target: Target,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        let _locks = self.lock_items(None).await.ok_or(failed.clone())?;
        if self.is_traded(charge) || matches!(target, Target::Item(id) if self.is_traded(id)) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        let items: Vec<&Item> = match target {
            // TODO: In which order retail filled them. It isn't that of their IDs, their slots or
            // their mana.
            Target::Own => {
                let worn = inventory.items().iter();
                let worn = worn.filter(|it| it.worn_in().is_some() && !self.is_traded(it.id));
                worn.filter(|item| mana(item).0 < mana(item).1).collect()
            }
            Target::Item(id) => vec![inventory.carried(id).map_err(|_| WeenieError::None)?],
        };
        let useless = match (target, items.first()) {
            (Target::Own, None) => Some("No wielded items require mana.".into()),
            (Target::Item(_), Some(item)) => match item.stack.mana() {
                None => Some(NOT_ON_THAT.into()),
                // This text is from ACE.
                Some((left, max)) if left >= max => {
                    let name = &item.stack.definition.name;
                    Some(format!("The {name} is already full of mana."))
                }
                Some(_) => None,
            },
            _ => None,
        };
        if let Some(text) = useless {
            let mut outputs = self.build_textbox_string(&text);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(outputs);
        }

        let needs: Vec<_> = items.iter().map(|item| mana(item)).collect();
        let lacks = needs.iter().map(|(left, max)| max.saturating_sub(*left));
        let lacks = lacks.fold(0, u32::saturating_add).saturating_sub(gives);
        let mut filled = Vec::new();
        for (item, more) in items.iter().zip(share(gives, &needs)) {
            if more > 0 {
                let stack = item.stack.filled(more).ok_or(failed.clone())?;
                filled.push(Item {
                    stack,
                    ..(*item).clone()
                });
            }
        }
        let exchange = inventory.charge(charge, filled.clone());
        let mut exchange = exchange.map_err(|_| failed.clone())?;
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_CHARGE of {character_id}"),
                });
                return Err(failed);
            }
        };
        if let Some(presence) = &self.presence {
            let now = (self.now_fn)();
            for item in &filled {
                if let Some(mana) = item.stack.mana_in_use() {
                    presence.refill_item(now, item.id, mana);
                }
            }
        }
        let (mut outputs, old) =
            self.settle_exchange("Mana charge", charge, &inventory, &mut exchange, moved);
        let names: Vec<_> = filled
            .iter()
            .map(|it| it.stack.definition.name.as_str())
            .collect();
        outputs.extend(self.build_textbox_string(&describe(gives, target, &names, lacks)));
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        outputs.extend(self.build_textbox_string("The Mana Stone is destroyed."));
        outputs.extend(self.build_use_done(WeenieError::None));
        let used: Vec<Item> = exchange.taken.into_iter().take(1).collect();
        outputs.extend(self.build_used_up(&used));
        outputs.extend(self.build_watched_mana(&filled));
        Ok(outputs)
    }
}
