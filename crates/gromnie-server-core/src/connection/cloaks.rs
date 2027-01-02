//! Telling a player that their cloak has reached a level: see `crate::cloaks`.
//!
//! The messages and their order are from 34 cloaks in retail captures of January 2017. None told
//! clients that a cloak had more experience: they only see that when they examine it.

use std::time::Duration;

use asheron_rs::enums::ChatFragmentType;

use super::Connection;
use super::hand_ins::Talk;
use super::kills::RETRY_AFTER;
use super::waking::time_left;
use crate::spells::SpellRecord;
use crate::world::{ItemSpells, Presence, Risen};

/// `AetheriaLevelUp` in ACE's `PlayScript`, and how strong it was every time.
const LEVEL_UP: (i32, f32) = (0xA1, 1.0);

/// The spells of a cloak that has reached a level, and its ID.
pub(super) struct NewSpells(u32, ItemSpells);

impl Connection {
    /// If the character's cloak has reached a level, tell the player, and end the spell that it had
    /// before. In the captures, the character's own experience came next, and then what
    /// `begin_risen` does with the new spell. `telling` is how much experience an NPC gives that
    /// the player hears of next.
    pub(super) async fn raise_cloak(&mut self, telling: u64) -> (Vec<Vec<u8>>, Option<NewSpells>) {
        self.raising_waits_until = None;
        let untold: u64 = self.flow.talks.iter().map(Talk::untold_for_cloak).sum();
        let untold = untold.saturating_sub(telling);
        let presence = self.presence.as_ref();
        let risen = presence.and_then(|it| it.risen_cloak(untold));
        let Some(risen) = risen else {
            return (Vec::new(), None);
        };
        let Risen { id, stack, level } = &risen;
        let spells = match self.item_spells(*id, stack).await {
            Ok(spells) => spells.map(|spells| NewSpells(*id, spells)),
            Err(err) => {
                // The old one goes on until then.
                self.log(&format!("STORE_ERROR spells: {err}"));
                self.raising_waits_until = Some((self.now_fn)() + RETRY_AFTER);
                return (Vec::new(), None);
            }
        };
        // Another player can have got the cloak while this read the spell.
        let presence = self.presence.as_ref();
        if !presence.is_some_and(|it| it.tell_of_cloak(&risen)) {
            return (Vec::new(), None);
        }
        let name = &stack.definition.name;
        let text = format!("Your {name} has increased in power to level {level}!");
        let mut outputs = self.build_textbox_string(&text);
        outputs.extend(self.end_worn_spells());
        (outputs, spells)
    }

    /// How long until this tries again to tell the player about a level, if it couldn't read the
    /// new spell.
    pub(super) fn raises_cloak_in(&self, now: f64) -> Option<Duration> {
        if self.logging_off.is_some() {
            return None;
        }
        Some(time_left(self.raising_waits_until?, now, RETRY_AFTER))
    }

    pub(super) async fn raise_cloak_late(&mut self) -> Vec<Vec<u8>> {
        if self.raises_cloak_in((self.now_fn)()) != Some(Duration::ZERO) {
            return Vec::new();
        }
        let (mut outputs, spells) = self.raise_cloak(0).await;
        outputs.extend(self.begin_risen(spells).await);
        outputs
    }

    /// How long until the character's cloak casts a spell on them. That's at once, unless it
    /// couldn't be stored.
    pub(super) fn weaves_in(&self, now: f64) -> Option<Duration> {
        if self.logging_off.is_some() || !self.presence.as_ref()?.weaves() {
            return None;
        }
        let waits_until = self.weaving_waits_until;
        Some(waits_until.map_or(Duration::ZERO, |at| time_left(at, now, RETRY_AFTER)))
    }

    /// The character's cloak casts a spell on them, if it's time for that. In the captures, the spell
    /// was the first thing that the player heard of the hit, but here it has to be stored first.
    pub(super) async fn weave(&mut self) -> Vec<Vec<u8>> {
        if !self.presence.as_ref().is_some_and(Presence::weaves) {
            // The spell that this waited for is gone, as the character died.
            self.weaving_waits_until = None;
            return Vec::new();
        }
        if self.weaves_in((self.now_fn)()) != Some(Duration::ZERO) {
            return Vec::new();
        }
        self.weaving_waits_until = None;
        let Some(number) = self.presence.as_ref().and_then(Presence::take_woven) else {
            return Vec::new();
        };
        let world = self.world.clone();
        let (spell, begun) = match world.spell(&*self.store, number).await {
            Ok(Some(spell)) => {
                let begun = self.enchant(&spell).await;
                (spell, begun)
            }
            Ok(None) => return Vec::new(),
            Err(err) => {
                self.log(&format!("STORE_ERROR spells: {err}"));
                (SpellRecord::default(), None)
            }
        };
        let Some((begun, _)) = begun else {
            self.weaving_waits_until = Some((self.now_fn)() + RETRY_AFTER);
            if let Some(presence) = &self.presence {
                presence.weave_later(number);
            }
            return Vec::new();
        };
        // They read about the hit first.
        let mut outputs = self.drain_mailbox();
        outputs.extend(begun);
        let (id, name) = self.actor_identity();
        let text = format!("The cloak of {name} weaves the magic of {}!", spell.name);
        let (script, speed) = (spell.script as i32, spell.intensity());
        outputs.extend(self.build_script(id, script, speed));
        outputs.extend(self.build_weaving(&text));
        if let Some(presence) = &self.presence {
            presence.show_weaving((script, speed), text);
        }
        outputs
    }

    pub(super) fn build_weaving(&mut self, text: &str) -> Vec<Vec<u8>> {
        self.build_typed_textbox_string(text, ChatFragmentType::Spellcasting)
    }

    /// The new spell works from now on, which everyone near can see.
    pub(super) async fn begin_risen(&mut self, spells: Option<NewSpells>) -> Vec<Vec<u8>> {
        let Some(NewSpells(id, spells)) = spells else {
            return Vec::new();
        };
        // It can also be gone since the player heard of its level.
        let presence = self.presence.as_ref();
        if !presence.is_some_and(|it| it.wears_cloak(id)) {
            return Vec::new();
        }
        let (mut outputs, mut effects) = self.begin_item_spells(id, spells).await;
        effects.on_wearer.insert(0, LEVEL_UP);
        outputs.extend(self.show_on_wearer(&effects));
        outputs
    }
}
