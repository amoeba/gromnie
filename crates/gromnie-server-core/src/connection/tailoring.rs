//! Using an Armor Tailoring Kit on armor, or what that makes on other armor. It starts as all
//! crafting does, see `crafting`.
//!
//! The first came in the same order in all 18 cases in the captures from January 2017. In the 15
//! cases of the second, only the order of what changes about the armor was different.

use asheron_rs::enums::{
    PropertyBool, PropertyDataId, PropertyFloat, PropertyString, S2CMessage, WeenieError,
};
use asheron_rs::messages::s2c::{
    QualitiesUpdateBool, QualitiesUpdateDataId, QualitiesUpdateFloat, QualitiesUpdateString,
};
use asheron_rs::types::ObjectId;

use super::Connection;
use super::crafting::{Attempt, Failure};
use crate::items::Item;
use crate::looks::clothing::CLOTHES_PALETTE;
use crate::protocol;
use crate::recipes::Outcome;
use crate::tailoring::{OFF, ONTO, Tailoring, Unsuited};

impl Connection {
    /// The clap is over. It always works.
    pub(super) async fn tailor(
        &mut self,
        attempt: &Attempt,
        found: Result<Tailoring, Unsuited>,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let tailoring = found.map_err(|Unsuited| Failure::Unsuited)?;
        let Attempt {
            inventory,
            source,
            target,
        } = attempt;
        let definition = self.find_definition(tailoring.class(&target.stack)).await;
        let definition = definition.ok_or(Failure::Failed)?;
        let made = tailoring.apply(&target.stack, &definition);
        let made = made.ok_or(Failure::Failed)?;
        if let Tailoring::Off(_) = tailoring {
            let outcome = Outcome {
                source_used: 1,
                target_used: 1,
                result: Some(made),
                text: OFF.into(),
            };
            return self.craft(attempt, &outcome, None).await;
        }
        let exchange = inventory.tinker(source.id, target.id, Some(made.clone()));
        let mut exchange = exchange.map_err(|_| Failure::Failed)?;
        let mut outputs = self
            .store_craft("Tailoring", attempt, &mut exchange, None)
            .await?;

        let item = Item {
            stack: made,
            ..target.clone()
        };
        outputs.extend(self.build_color(&item));
        let sequences = self.flow.item_sequences.entry(item.id).or_default();
        sequences.tailored = sequences.tailored.wrapping_add(1);
        let sequence = sequences.tailored;
        outputs.extend(self.build_new_look(sequence, &item));
        outputs.extend(self.build_textbox_string(ONTO));
        outputs.extend(self.build_item_gone(source.id));
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs.extend(self.build_new_name(sequence, &item));
        outputs.extend(self.build_changed_item(&item));
        Ok(outputs)
    }

    /// All but its color, which comes before this, and its name.
    fn build_new_look(&mut self, sequence: u8, item: &Item) -> Vec<Vec<u8>> {
        let object_id = ObjectId(item.id);
        let definition = &item.stack.definition;
        let mut outputs = Vec::new();
        // All girths take dye. Retail also sent the other one each time.
        for (key, value) in [
            (PropertyBool::Dyable, true),
            (PropertyBool::IgnoreCloIcons, false),
        ] {
            let update = protocol::encode_message(&QualitiesUpdateBool {
                sequence,
                object_id,
                key,
                value,
            });
            outputs.extend(self.build_ui_message(S2CMessage::QualitiesUpdateBool as u32, &update));
        }
        outputs.extend(self.build_icon(item));
        for (key, value) in [
            (PropertyDataId::Setup, definition.setup_id),
            (
                PropertyDataId::ClothingBase,
                definition.clothing_id.unwrap_or_default(),
            ),
            (
                PropertyDataId::PaletteBase,
                definition.base_palette.unwrap_or(CLOTHES_PALETTE),
            ),
        ] {
            let update = protocol::encode_message(&QualitiesUpdateDataId {
                sequence,
                object_id,
                key,
                value,
            });
            outputs
                .extend(self.build_ui_message(S2CMessage::QualitiesUpdateDataId as u32, &update));
        }
        let update = protocol::encode_message(&QualitiesUpdateFloat {
            sequence,
            object_id,
            key: PropertyFloat::Shade,
            value: definition.shade.unwrap_or_default().into(),
        });
        outputs.extend(self.build_ui_message(S2CMessage::QualitiesUpdateFloat as u32, &update));
        outputs
    }

    /// Its name, and what players read about it.
    fn build_new_name(&mut self, sequence: u8, item: &Item) -> Vec<Vec<u8>> {
        let definition = &item.stack.definition;
        let description = definition.description.clone().unwrap_or_default();
        let mut outputs = Vec::new();
        for (key, value) in [
            (PropertyString::Name, definition.name.clone()),
            (PropertyString::LongDesc, description),
        ] {
            let update = protocol::encode_message(&QualitiesUpdateString {
                sequence,
                key,
                object_id: ObjectId(item.id),
                value,
            });
            outputs
                .extend(self.build_ui_message(S2CMessage::QualitiesUpdateString as u32, &update));
        }
        outputs
    }
}
