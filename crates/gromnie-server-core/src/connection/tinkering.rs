//! Using a bag of salvage on an item. It starts as all crafting does, see `crafting`.
//!
//! The answers come in the order of the captures from January 2017, by the numbers of the messages:
//! some arrived a little late. From the text on, it was the same in all 270 successes, 24 of them
//! imbues, and in all 21 failures. Before that, the burden and the icon sometimes changed places. 4
//! of the successes also had the stack size of the bag, and 2 its container. Nobody knows why, so
//! those are left out here.

use asheron_rs::enums::{
    ChatFragmentType, PropertyDataId, PropertyString, S2CMessage, WeenieError,
};
use asheron_rs::messages::s2c::{ItemUpdateObject, QualitiesUpdateDataId, QualitiesUpdateString};
use asheron_rs::types::ObjectId;

use super::Connection;
use super::crafting::{Attempt, Crafting, Decision, Failure};
use crate::items::Item;
use crate::protocol;
use crate::tinkering::{Tinkering, Unfit, describe};

/// What the IDs of icons start with.
const ICONS: u32 = 0x0600_0000;

impl Connection {
    /// The clap is over, or the player said yes.
    pub(super) async fn tinker(
        &mut self,
        crafting: Crafting,
        attempt: &Attempt,
        found: Result<Tinkering, Unfit>,
        is_confirmed: bool,
    ) -> Result<Vec<Vec<u8>>, Failure> {
        let tinkering = found.map_err(|unfit| match unfit {
            Unfit::NoRecipe => Failure::NoRecipe,
            Unfit::Because(text) => Failure::Unfit(text),
        })?;
        let chance = |level| tinkering.chance(level);
        let works = match self.decide(tinkering.skill, chance, is_confirmed).await? {
            Decision::Ask(chance) => return Ok(self.ask(crafting, chance)),
            Decision::Try(works) => works,
        };
        let (_, name) = self.actor_identity();
        let Attempt {
            inventory,
            source,
            target,
        } = attempt;
        let improved = match works {
            true => Some(tinkering.improve(&target.stack, &name)),
            false => None,
        };
        let improved = improved.map(|it| it.ok_or(Failure::Failed)).transpose()?;
        let exchange = inventory.tinker(source.id, target.id, improved.clone());
        let mut exchange = exchange.map_err(|_| Failure::Failed)?;
        let practiced = works.then(|| (tinkering.skill, tinkering.difficulty()));
        let inscription = self.load_inscription(target.id).await;
        let scribe = inscription.map(|it| it.scribe);
        let mut outputs = self
            .store_craft("Tinkering", attempt, &mut exchange, practiced)
            .await?;

        let improved = improved.map(|stack| Item {
            stack,
            ..target.clone()
        });
        if let Some(item) = &improved {
            outputs.extend(self.build_tinkerer(item, &name));
        }
        let stacks = [&source.stack, &target.stack];
        let text = describe(&name, stacks, scribe.as_deref(), works);
        if let Some(presence) = &self.presence {
            presence.tell_of_tinkering(&text);
        }
        outputs.extend(self.build_tinkered(&text));
        if let Some(item) = &improved {
            outputs.extend(self.build_changed_item(item));
        }
        outputs.extend(self.build_item_gone(source.id));
        if improved.is_none() {
            outputs.extend(self.build_item_gone(target.id));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        Ok(outputs)
    }

    pub(super) fn build_tinkered(&mut self, text: &str) -> Vec<Vec<u8>> {
        self.build_typed_textbox_string(text, ChatFragmentType::Craft)
    }

    /// Retail also sent the icon, even if it was the same as before.
    fn build_tinkerer(&mut self, item: &Item, name: &str) -> Vec<Vec<u8>> {
        let sequences = self.flow.item_sequences.entry(item.id).or_default();
        sequences.tinkerer = sequences.tinkerer.wrapping_add(1);
        sequences.icon = sequences.icon.wrapping_add(1);
        let object_id = ObjectId(item.id);
        let tinkerer = protocol::encode_message(&QualitiesUpdateString {
            sequence: sequences.tinkerer,
            key: PropertyString::TinkerName,
            object_id,
            value: name.into(),
        });
        let icon = protocol::encode_message(&QualitiesUpdateDataId {
            sequence: sequences.icon,
            object_id,
            key: PropertyDataId::Icon,
            value: ICONS | item.stack.definition.icon,
        });
        let mut outputs =
            self.build_ui_message(S2CMessage::QualitiesUpdateString as u32, &tinkerer);
        outputs.extend(self.build_ui_message(S2CMessage::QualitiesUpdateDataId as u32, &icon));
        outputs
    }

    /// The player's own item is different now.
    fn build_changed_item(&mut self, item: &Item) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let object = self.describe_own(character_id, item, 0);
        let object = protocol::encode_message(&ItemUpdateObject {
            object_id: object.object_id,
            object_desc: object.object_description,
            physics_desc: object.physics_description,
            weenie_desc: object.weenie_description,
        });
        self.build_object_message(S2CMessage::ItemUpdateObject as u32, &object)
    }
}
