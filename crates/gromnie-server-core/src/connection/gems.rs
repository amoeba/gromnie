//! Gems that cast a spell on whoever uses them, or open a portal. The character says nothing and
//! makes no gesture, and it takes no mana and no skill.
//!
//! The messages, their order, the texts and all numbers are from retail captures of January
//! 2017, where Blackmoor's Favor was used 1,187 times, Gem of Stillness 70 times, and other gems
//! that are used up 8 times. The Holtburg Portal Gem opened a portal 38 times.

use asheron_rs::enums::{ChatFragmentType, WeenieError};

use super::Connection;
use super::contracts::UsedUp;
use super::enchantments::{Ended, end_by};
use super::examine::is_olthoi;
use crate::enchantments::{Enchantment, Enchantments, Standing};
use crate::items::definitions::Definition;
use crate::items::is_item_id;
use crate::items::moves::Inventory;
use crate::portals::Portal;
use crate::spells::{SpellEffect, SpellRecord};
use crate::world::character_locks::CharacterLocks;

/// Begin the cooldown of an item that this character uses at this age. `None` if it has none.
pub(super) fn start_cooldown(
    definition: &Definition,
    character_id: u32,
    enchantments: &mut Enchantments,
    age: f64,
) -> Option<Enchantment> {
    let (cooldown, seconds) = definition.cooldown()?;
    let cooldown = Enchantment::cooldown(cooldown, seconds, character_id, age);
    enchantments.cool_down(cooldown.clone());
    Some(cooldown)
}

/// What the spell of a gem did
enum Worked {
    /// It lasts.
    Begun(Enchantment, Standing),
    /// It ended other spells.
    Ended(Ended),
}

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
        if let Some(outputs) = self.refuse_olthoi() {
            return Ok(Some(outputs));
        }
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        if let Some(outputs) = self.build_wait(definition) {
            return Ok(Some(outputs));
        }
        let spell = self.world.spell(&*self.store, number).await;
        let spell = spell.map_err(|err| {
            self.log(&format!("STORE_ERROR spells: {err}"));
            failed.clone()
        })?;
        // Where the gateway leads, for a gem that opens one.
        let portal = definition.portal;
        let portal = portal.and_then(|class| self.world.portal_for_gem(class));
        let spell = spell.filter(|it| match it.does() {
            Some(SpellEffect::EnchantSelf | SpellEffect::DispelSelf) => true,
            Some(SpellEffect::SummonFirstPortal) => portal.is_some(),
            _ => false,
        });
        let Some(spell) = spell else {
            let class = item.stack.class();
            self.log(&format!("UNUSABLE_SPELL {number} of item {class}"));
            return Err(failed);
        };
        let dispels = spell.does() == Some(SpellEffect::DispelSelf);
        // As in ACE (`Gem.cs`), the gem stays then. What players are told is as for spells.
        let now = (self.now_fn)();
        if dispels
            && self
                .presence
                .as_ref()
                .is_some_and(|it| it.cannot_escape(now))
        {
            return Ok(Some(
                self.build_cast_error(WeenieError::YouHaveBeenInPKBattleTooRecently),
            ));
        }
        let world = self.world.clone();
        let known = match dispels {
            true => Some(self.known_spells(&world).await.ok_or(failed.clone())?),
            false => None,
        };

        // The cooldown also starts for those who do something else, who get nothing for it. In
        // the captures, that was so 3 of 3 times, and ACE does the same (`WorldObject_Use.cs`).
        // A gem that would be used up stays, which the captures don't show.
        //
        // Gems also work in the middle of a jump, unlike in ACE (`Gem.ActOnUse`): in the
        // captures, one that opens a portal did. They don't show it for others.
        let is_busy = self.is_busy();
        let enchants = !is_busy && spell.does() != Some(SpellEffect::SummonFirstPortal);
        if definition.cooldown().is_none() && is_busy {
            return Err(WeenieError::YoureTooBusy);
        }
        let begin = |enchantments: &mut Enchantments, age| {
            let cooldown = start_cooldown(definition, character_id, enchantments, age);
            let cast = || match &known {
                Some(known) => Worked::Ended(end_by(known, &spell, enchantments, age as u32)),
                None => {
                    let cast = Enchantment::cast(&spell, character_id, age as u32);
                    let (begun, standing) = enchantments.add(cast);
                    Worked::Begun(begun, standing)
                }
            };
            (cooldown, enchants.then(cast))
        };
        let is_kept = is_busy || definition.unlimited_use == Some(1);
        let locks = self.lock_items(None).await.ok_or(failed.clone())?;
        let (mut used, (cooldown, cast)) = if is_kept {
            let begun = self.change_enchantments(&locks, begin).await;
            (None, begun.ok_or(failed)?)
        } else {
            let begun = self.use_up_and_change(&locks, id, &inventory, None, begin);
            let begun = begun.await;
            let (used, begun) = begun.ok_or(failed)?;
            (Some(used), begun)
        };
        // As in `dispel`: the client has to hear first that a spell began.
        let mut outputs = match dispels {
            true => self.drain_mailbox(),
            false => Vec::new(),
        };
        drop(locks);
        let given = used.as_mut().map(|it| std::mem::take(&mut it.outputs));
        outputs.extend(given.unwrap_or_default());
        if let Some(cooldown) = cooldown {
            outputs.extend(self.build_enchantment(&cooldown));
        }
        if is_busy {
            outputs.extend(self.build_use_done(WeenieError::YoureTooBusy));
            return Ok(Some(outputs));
        }
        let Some(worked) = cast else {
            outputs.extend(self.build_opening(&spell, portal.as_deref(), used.as_ref()));
            return Ok(Some(outputs));
        };
        let suffix = match worked {
            Worked::Begun(enchantment, standing) => {
                outputs.extend(self.build_enchantment(&enchantment));
                self.describe_standing(&spell, standing).await
            }
            Worked::Ended(ended) => {
                outputs.extend(self.build_dispelled(&ended.spells));
                ended.describe("dispel")
            }
        };
        let text = format!("You cast {} on yourself{suffix}", spell.name);
        outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
        if let Some(used) = &used {
            outputs.extend(self.build_new_burden(used));
        }
        outputs.extend(self.build_use_done(WeenieError::None));
        let (script, strength) = (spell.script as i32, spell.intensity());
        outputs.extend(self.build_script(character_id, script, strength));
        if let Some(presence) = &self.presence {
            presence.show_effect(script, strength);
        }
        if let Some(used) = &used {
            outputs.extend(self.build_used_up(&used.items));
        }
        Ok(Some(outputs))
    }

    /// Open the gateway of a gem. The order is that of 27 of the 38 captured uses. In 34, the
    /// character was told to stand still.
    ///
    /// Nothing keeps the gem from working, not even a fight with another player. That's as in ACE,
    /// where only spells that players cast can be refused (`HandleCastSpell_PortalSummon` in
    /// `WorldObject_Magic.cs`).
    fn build_opening(
        &mut self,
        spell: &SpellRecord,
        portal: Option<&Portal>,
        used: Option<&UsedUp>,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.build_use_done(WeenieError::None);
        if let Some(used) = used {
            outputs.extend(self.build_new_burden(used));
        }
        outputs.extend(self.halt());
        // What the character was on its way to is off. In ACE, using any item does that
        // (`HandleActionUseItem` in `Player_Use.cs`). The captures don't show it.
        outputs.extend(self.forget_errand());
        if let Some(used) = used {
            outputs.extend(self.build_used_up(&used.items));
        }
        if let (Some(presence), Some(portal)) = (&self.presence, portal) {
            presence.summon((self.now_fn)(), portal, f64::from(spell.lasts));
        }
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// What the client is told if the character is an Olthoi, who can't use such items.
    pub(super) fn refuse_olthoi(&mut self) -> Option<Vec<Vec<u8>>> {
        let presence = self.presence.as_ref()?;
        if !is_olthoi(presence.heritage()) {
            return None;
        }
        let mut outputs = self.build_status("Olthoi can't interact with that!");
        outputs.extend(self.build_use_done(WeenieError::None));
        Some(outputs)
    }

    /// What the client is told if the character has to wait before they can use such an item
    /// again. `None` if they don't.
    pub(super) fn build_wait(&mut self, definition: &Definition) -> Option<Vec<Vec<u8>>> {
        let (cooldown, _) = definition.cooldown()?;
        let presence = self.presence.as_ref()?;
        let left = presence.cooldown_left((self.now_fn)(), cooldown)?;
        // In the captures, it was rounded up.
        let seconds = left.ceil();
        let text = format!("You cannot use that item again for {seconds} seconds!");
        let mut outputs = self.build_status(&text);
        outputs.extend(self.build_use_done(WeenieError::None));
        Some(outputs)
    }

    /// Use up one of an item, which can give a contract, and change the enchantments of the
    /// player's own character as in `change_enchantments`. All of that is stored at once. `None`
    /// if that fails.
    pub(super) async fn use_up_and_change<T>(
        &mut self,
        locks: &CharacterLocks,
        id: u32,
        inventory: &Inventory,
        contract: Option<u32>,
        change: impl FnOnce(&mut Enchantments, f64) -> T,
    ) -> Option<(UsedUp, T)> {
        let presence = self.presence.as_ref()?;
        // A death has to be stored first, as that ends all spells.
        if presence.has_unstored_death() {
            return None;
        }
        let age = presence.exact_age((self.now_fn)())?;
        let old = self.stored_stats().await?;
        let mut stats = old.clone();
        // What the character wears has a say in how the spell gets along with others.
        let (character_id, _) = self.actor_identity();
        self.add_worn_spells(character_id, &mut stats);
        let outcome = change(&mut stats.enchantments, age);
        stats.enchantments.set_worn(Vec::new());
        let used = self.use_up(locks, id, inventory, [&old, &stats], contract);
        let used = used.await?;
        if let Some(presence) = &self.presence {
            presence.set_stats((self.now_fn)(), &stats);
        }
        Some((used, outcome))
    }
}
