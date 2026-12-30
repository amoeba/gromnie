//! Using a pot of dye on armor. It starts as all crafting does, see `crafting`.
//!
//! The answers are as in 97 tries in the captures from January 2017.

use std::sync::Arc;

use asheron_rs::enums::{PropertyInt, S2CMessage, WeenieError};
use asheron_rs::messages::s2c::QualitiesUpdateInt;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::crafting::{Attempt, Crafting, Decision, Failure};
use crate::dyes::{Dyeing, FAILED, Undyeable, WORKED};
use crate::items::Item;
use crate::items::deals::NoDeal;
use crate::items::definitions::{COOKING_POT, Definition};
use crate::protocol;

impl Connection {
    /// The clap is over, or the player said yes. The pot is empty after that, either way.
    pub(super) async fn dye(
        &mut self,
        crafting: Crafting,
        attempt: &Attempt,
        found: Result<Dyeing, Undyeable>,
        is_confirmed: bool,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let dyeing = found.map_err(|reason| match reason {
            Undyeable::NoRecipe => Failure::NoRecipe,
            Undyeable::Because(text) => Failure::Unfit(text),
            Undyeable::NoLooks => {
                let class = attempt.target.stack.class();
                self.log(&format!(
                    "No dye for {class}: this server doesn't have its colors, see import-looks"
                ));
                Failure::Failed
            }
        })?;
        let empty = self.empty_pot().await.ok_or(Failure::Failed)?;
        let Attempt {
            inventory,
            source,
            target,
        } = attempt;
        // Before the dialog too, as the player would say yes to nothing.
        let exchange = |works| {
            let item = Item {
                stack: dyeing.apply(&target.stack, works).ok_or(Failure::Failed)?,
                ..target.clone()
            };
            let exchange = inventory.dye(source.id, item.clone(), &empty);
            match exchange {
                Ok(exchange) => Ok((item, exchange)),
                Err(NoDeal::NoRoom) => Err(Failure::NoRoom),
                Err(_) => Err(Failure::Failed),
            }
        };
        exchange(true)?;
        let chance = |level| dyeing.chance(level);
        let works = match self.decide(dyeing.skill, chance, is_confirmed).await? {
            Decision::Ask(chance) => return Ok(self.ask(crafting, chance)),
            Decision::Try(works) => works,
        };
        let (item, mut exchange) = exchange(works)?;
        let practiced = works.then(|| (dyeing.skill, dyeing.difficulty()));
        let mut outputs = self
            .store_craft("Dyeing", attempt, &mut exchange, practiced)
            .await?;

        outputs.extend(self.build_color(&item));
        if !works {
            outputs.extend(self.build_armor_level(&item));
        }
        outputs.extend(self.build_icon(&item));
        outputs.extend(self.build_textbox_string(if works { WORKED } else { FAILED }));
        outputs.extend(self.build_changed_item(&item));
        for pot in exchange.taken.iter().filter(|it| it.id == source.id) {
            outputs.extend(match pot.stack.amount {
                0 => self.build_item_gone(pot.id),
                _ => self.build_stack_size(pot),
            });
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        for pot in &exchange.given {
            outputs.extend(self.build_given_item(pot));
        }
        Ok(outputs)
    }

    /// What's left of the dye.
    async fn empty_pot(&self) -> Option<Arc<Definition>> {
        match self.store.item_definitions(&[COOKING_POT]).await {
            Ok(definitions) => definitions.into_iter().next().map(Arc::new),
            Err(err) => {
                self.log(&format!("STORE_ERROR item_definitions: {err}"));
                None
            }
        }
    }

    fn build_color(&mut self, item: &Item) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item.id).or_default().color;
        *sequence = sequence.wrapping_add(1);
        let sequence = *sequence;
        let color = item.stack.definition.palette_template;
        self.build_number(sequence, item, PropertyInt::PaletteTemplate, color)
    }

    fn build_armor_level(&mut self, item: &Item) -> Vec<Vec<u8>> {
        let sequence = &mut self.flow.item_sequences.entry(item.id).or_default().armor;
        *sequence = sequence.wrapping_add(1);
        let sequence = *sequence;
        let armor = item.stack.definition.armor;
        self.build_number(sequence, item, PropertyInt::ArmorLevel, armor)
    }

    fn build_number(
        &mut self,
        sequence: u8,
        item: &Item,
        key: PropertyInt,
        value: Option<u32>,
    ) -> Vec<Vec<u8>> {
        let update = protocol::encode_message(&QualitiesUpdateInt {
            sequence,
            object_id: ObjectId(item.id),
            key,
            value: value.unwrap_or(0) as i32,
        });
        self.build_ui_message(S2CMessage::QualitiesUpdateInt as u32, &update)
    }
}
