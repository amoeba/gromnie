//! Mana stones take the mana of an item, which destroys that, and give it to others. Mana charges
//! only do the latter.
//!
//! The texts and their order are from retail captures of January 2017, unless it says otherwise:
//! 810 times that a stone took mana, and 1,232 times that something gave it. The client asks the
//! player first whether to destroy an item, and the server didn't. There was neither a gesture nor a
//! sound, and no skill mattered.

use asheron_rs::enums::{PropertyInt, WeenieError};

use super::Connection;
use super::contracts::UsedUp;
use crate::items::deals::Exchange;
use crate::items::mana::share;
use crate::items::moves::Inventory;
use crate::items::{Item, grouped, is_item_id};
use crate::world::examine::roll;

/// Who or what the player uses a stone or a charge on.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// Everything that they wear
    Own,
    Item(u32),
}

/// What the player reads when they use a mana stone or a charge on an item that never has mana: 16
/// times in the captures, once for a charge.
const NOT_ON_THAT: &str = "You can't use a Mana Stone on that!";
/// The same for an empty one, 11 times about the player, and once about an item.
const NO_MANA: &str = "That item has no Mana to drain.";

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
    /// Use a mana stone or a mana charge on the player or on an item. `None` if it's neither, or if
    /// the player doesn't have it. As in ACE, they can do that while they fight.
    pub(super) async fn use_mana_stone(&mut self, stone: u32, on: u32) -> Option<Vec<Vec<u8>>> {
        if !self.has_character() || !is_item_id(stone) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        // Whoever uses something else finds out about a failure there.
        let inventory = self.load_items(character_id).await?;
        inventory.carried(stone).ok()?.stack.charge()?;
        if self.is_busy() {
            // Retail said so in all 382 cases, and that it's done.
            let mut outputs = self.build_error(WeenieError::YoureTooBusy);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Some(outputs);
        }
        let target = match on == character_id {
            true => Target::Own,
            false => Target::Item(on),
        };
        let used = self.use_stone(stone, target).await;
        Some(used.unwrap_or_else(|reason| self.build_use_done(reason)))
    }

    async fn use_stone(&mut self, stone: u32, target: Target) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        let _locks = self.lock_items(None).await.ok_or(failed.clone())?;
        if self.is_traded(stone) || matches!(target, Target::Item(id) if self.is_traded(id)) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        let used = inventory.carried(stone).map_err(|_| WeenieError::None)?;
        match used.stack.charge().ok_or(failed)? {
            0 => self.drain(&inventory, used, target).await,
            gives => self.fill(&inventory, used, gives, target).await,
        }
    }

    /// Say why nothing happens.
    fn build_useless(&mut self, text: &str) -> Vec<Vec<u8>> {
        let mut outputs = self.build_textbox_string(text);
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }

    /// Destroy an item to get its mana, or one of a stack, as in ACE.
    ///
    /// The captures don't show what retail did about something that the player wears. As in ACE, it
    /// doesn't matter, and the client lets them choose that too. Clients refuse what's retained, but
    /// nothing here is.
    async fn drain(
        &mut self,
        inventory: &Inventory,
        stone: &Item,
        target: Target,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let Target::Item(id) = target else {
            return Ok(self.build_useless(NO_MANA));
        };
        // For an item that was gone already, both answers in the captures had no error.
        let item = inventory.carried(id).map_err(|_| WeenieError::None)?;
        let had = match item.stack.mana() {
            None => return Ok(self.build_useless(NOT_ON_THAT)),
            Some((0, _)) => return Ok(self.build_useless(NO_MANA)),
            Some((had, _)) => had,
        };
        let takes = stone.stack.takes(had).ok_or(failed.clone())?;
        let exchange = inventory.drain(stone.id, id, takes);
        let exchange = exchange.map_err(|_| failed)?;
        let mut used = self.store_use(stone.id, inventory, exchange).await?;
        let mut outputs = std::mem::take(&mut used.outputs);
        outputs.extend(self.build_new_burden(&used));
        let name = &item.stack.definition.name;
        outputs.extend(self.build_textbox_string(&format!(
            "The Mana Stone drains {} points of mana from the {name}.\nThe {name} is destroyed.",
            grouped(takes.into())
        )));
        outputs.extend(self.build_use_done(WeenieError::None));
        for changed in &used.items {
            outputs.extend(match changed.id == stone.id {
                true => self.build_glow(changed),
                false => self.build_used_up(std::slice::from_ref(changed)),
            });
        }
        Ok(outputs)
    }

    /// Give a stone's mana to items.
    async fn fill(
        &mut self,
        inventory: &Inventory,
        stone: &Item,
        gives: u32,
        target: Target,
    ) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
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
            return Ok(self.build_useless(&text));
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
        let chance = stone.stack.definition.break_chance;
        let breaks = roll() < chance.unwrap_or(1.0);
        let exchange = inventory.charge(stone.id, breaks, filled.clone());
        let exchange = exchange.map_err(|_| failed)?;
        let mut used = self.store_use(stone.id, inventory, exchange).await?;
        let mut outputs = std::mem::take(&mut used.outputs);
        if let Some(presence) = &self.presence {
            let now = (self.now_fn)();
            for item in &filled {
                if let Some(mana) = item.stack.mana_in_use() {
                    presence.refill_item(now, item.id, mana);
                }
            }
        }
        let names: Vec<_> = filled
            .iter()
            .map(|it| it.stack.definition.name.as_str())
            .collect();
        outputs.extend(self.build_textbox_string(&describe(gives, target, &names, lacks)));
        if breaks {
            outputs.extend(self.build_new_burden(&used));
            outputs.extend(self.build_textbox_string("The Mana Stone is destroyed."));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        let stone = used.items.iter().find(|it| it.id == stone.id);
        outputs.extend(match stone {
            Some(stone) if breaks => self.build_used_up(std::slice::from_ref(stone)),
            Some(stone) => self.build_glow(stone),
            None => Vec::new(),
        });
        outputs.extend(self.build_watched_mana(&filled));
        Ok(outputs)
    }

    /// Store all that using a stone changes at once, or nothing. The caller has the lock.
    async fn store_use(
        &mut self,
        stone: u32,
        inventory: &Inventory,
        mut exchange: Exchange,
    ) -> Result<UsedUp, WeenieError> {
        let (character_id, _) = self.actor_identity();
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_MANA_STONE of {character_id}"),
                });
                return Err(WeenieError::ActionCancelled);
            }
        };
        let (outputs, old) =
            self.settle_exchange("Mana stone", stone, inventory, &mut exchange, moved);
        let burden = self.flow.load.burden();
        Ok(UsedUp {
            outputs,
            burden: Some(burden).filter(|it| *it != old.burden()),
            items: exchange.taken,
        })
    }

    /// Tell the client whether the stone is full or empty now.
    fn build_glow(&mut self, stone: &Item) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(stone.id).or_default().glow;
        *sequence = sequence.wrapping_add(1);
        let sequence = *sequence;
        let glow = stone.stack.icon_effects();
        self.build_number(sequence, stone, PropertyInt::UiEffects, glow)
    }
}
