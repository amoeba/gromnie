//! Gems that cast a spell on whoever uses them. The character doesn't move or say anything,
//! and it takes no mana and no skill.
//!
//! The messages, their order, the texts and all numbers are from retail captures of January
//! 2017, where Blackmoor's Favor was used 1,187 times.

use asheron_rs::enums::{ChatFragmentType, WeenieError};

use super::Connection;
use crate::enchantments::Enchantment;
use crate::items::is_item_id;
use crate::spells::SpellEffect;

impl Connection {
    /// Use a gem. Returns `None` if it isn't one that the character has.
    pub(super) async fn use_gem(&mut self, id: u32) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) {
            return Ok(None);
        }
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        let Ok(item) = inventory.carried(id) else {
            return Ok(None);
        };
        let definition = &item.stack.definition;
        let Some(number) = definition.casts() else {
            return Ok(None);
        };
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let cooldown = definition.cooldown();
        let left = cooldown.and_then(|(cooldown, _)| {
            let presence = self.presence.as_ref()?;
            presence.cooldown_left((self.now_fn)(), cooldown)
        });
        if let Some(left) = left {
            // In the captures, it was rounded up.
            let seconds = left.ceil();
            let text = format!("You cannot use that item again for {seconds} seconds!");
            let mut outputs = self.build_status(&text);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Ok(Some(outputs));
        }
        let spell = self.world.spell(&*self.store, number).await;
        let spell = spell.map_err(|err| {
            self.log(&format!("STORE_ERROR spells: {err}"));
            failed.clone()
        })?;
        let spell = spell.filter(|it| it.does() == Some(SpellEffect::EnchantSelf));
        let Some(spell) = spell else {
            let class = item.stack.class();
            self.log(&format!("UNKNOWN_SPELL {number} of item {class}"));
            return Err(failed);
        };

        // The cooldown also starts for those who do something else, who get nothing for it. In
        // the captures, that was so 3 of 3 times, and ACE does the same (`WorldObject_Use.cs`).
        let is_busy = self.is_busy();
        let begun = self.change_enchantments(|enchantments, age| {
            let cooldown = cooldown.map(|(cooldown, seconds)| {
                let cooldown = Enchantment::cooldown(cooldown, seconds, character_id, age);
                enchantments.cool_down(cooldown.clone());
                cooldown
            });
            let cast = Enchantment::cast(&spell, character_id, age);
            (cooldown, (!is_busy).then(|| enchantments.add(cast)))
        });
        let (cooldown, cast) = begun.await.ok_or(failed)?;
        let mut outputs = Vec::new();
        if let Some(cooldown) = cooldown {
            outputs.extend(self.build_enchantment(&cooldown));
        }
        let Some((enchantment, standing)) = cast else {
            outputs.extend(self.build_use_done(WeenieError::YoureTooBusy));
            return Ok(Some(outputs));
        };
        outputs.extend(self.build_enchantment(&enchantment));
        let suffix = self.describe_standing(&spell, standing).await;
        let text = format!("You cast {} on yourself{suffix}", spell.name);
        outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
        outputs.extend(self.build_use_done(WeenieError::None));
        let (script, strength) = (spell.script as i32, spell.intensity());
        outputs.extend(self.build_script(character_id, script, strength));
        if let Some(presence) = &self.presence {
            presence.show_effect(script, strength);
        }
        Ok(Some(outputs))
    }
}
