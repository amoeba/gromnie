//! Telling a player that their cloak has reached a level: see `crate::cloaks`.
//!
//! The messages and their order are from 34 cloaks in retail captures of January 2017. None told
//! clients that a cloak had more experience: they only see that when they examine it.

use super::Connection;
use crate::world::{ItemSpells, Risen};

/// `AetheriaLevelUp` in ACE's `PlayScript`, and how strong it was every time.
const LEVEL_UP: (i32, f32) = (0xA1, 1.0);

/// The spells of a cloak that has reached a level, and its ID.
pub(super) struct NewSpells(u32, ItemSpells);

impl Connection {
    /// If the character's cloak has reached a level, tell the player, and end the spell that it had
    /// before. In the captures, the character's own experience came next, and then what
    /// `begin_risen` does with the new spell.
    pub(super) async fn raise_cloak(&mut self) -> (Vec<Vec<u8>>, Option<NewSpells>) {
        let risen = self.presence.as_ref().and_then(|it| it.risen_cloak());
        let Some(risen) = risen else {
            return (Vec::new(), None);
        };
        let Risen { id, stack, level } = &risen;
        let spells = match self.item_spells(*id, stack).await {
            Ok(spells) => spells.map(|spells| NewSpells(*id, spells)),
            Err(err) => {
                // The old one goes on until the character earns something again.
                self.log(&format!("STORE_ERROR spells: {err}"));
                return (Vec::new(), None);
            }
        };
        if let Some(presence) = &self.presence {
            presence.tell_of_cloak(&risen);
        }
        let name = &stack.definition.name;
        let text = format!("Your {name} has increased in power to level {level}!");
        let mut outputs = self.build_textbox_string(&text);
        outputs.extend(self.end_worn_spells());
        (outputs, spells)
    }

    /// The new spell works from now on, which everyone near can see.
    pub(super) async fn begin_risen(&mut self, spells: Option<NewSpells>) -> Vec<Vec<u8>> {
        let Some(NewSpells(id, spells)) = spells else {
            return Vec::new();
        };
        let (mut outputs, mut effects) = self.begin_item_spells(id, spells).await;
        effects.on_wearer.insert(0, LEVEL_UP);
        outputs.extend(self.show_on_wearer(&effects));
        outputs
    }
}
