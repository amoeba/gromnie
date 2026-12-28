//! The items whose spells work, as someone wears them, and the mana that this takes.

use std::collections::BTreeSet;

use super::{Presence, World};
use crate::enchantments::{Enchantment, Standing};
use crate::items::Mana;

/// An item whose spells work.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ItemSpells {
    /// The item's name.
    pub(crate) name: String,
    /// How much its spells add to the level of its armor.
    pub(crate) armor: u32,
    /// The numbers of those that do something to the item itself.
    pub(crate) spells: Vec<u16>,
    /// Those that work on whoever wears it.
    pub(crate) on_wearer: Vec<Enchantment>,
    pub(crate) mana: Mana,
    /// How much a new one has.
    pub(crate) max_mana: u32,
    /// Whether the player knows that there isn't much mana left.
    pub(crate) knows_low: bool,
}

impl ItemSpells {
    /// When the player has to hear of its mana, as how long the character has been played.
    fn next_news(&self) -> Option<u32> {
        let low = self.mana.is_low_at().filter(|_| !self.knows_low);
        low.or(self.mana.runs_out_at())
    }
}

/// What a player hears about the mana of an item: there isn't much left.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ManaNews {
    pub(crate) item: u32,
    pub(crate) name: String,
    /// Or there's none, and its spells don't work anymore.
    pub(crate) is_out: bool,
}

impl World {
    /// How many seconds a character in the world has been played.
    pub(crate) fn age_of(&self, character: u32, now: f64) -> Option<u32> {
        self.lock().sessions.get(&character)?.details.age(now)
    }
}

impl Presence {
    /// The spells of an item that the character wears work from now on, until it takes the
    /// item off or the mana is gone. `enchant_wearer` begins those that work on the character.
    pub(crate) fn begin_item_spells(&self, id: u32, spells: ItemSpells) {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        if let Some(session) = sessions.and_then(|it| it.get_mut(&self.character)) {
            session.item_spells.insert(id, spells);
        }
    }

    /// Spells of an item that the character wears begin to work on it. Returns them with their
    /// layers, and how they get along with the others.
    pub(crate) fn enchant_wearer(
        &self,
        now: f64,
        spells: Vec<Enchantment>,
    ) -> Vec<(Enchantment, Standing)> {
        let mut begun = Vec::new();
        if let Some(mut state) = self.world() {
            state.change_stats(now, self.character, |stats| {
                let new = spells.into_iter().map(|it| stats.enchantments.wear(it));
                begun.extend(new);
            });
        }
        begun
    }

    /// End the spells on the character whose items it doesn't wear anymore, or which have no
    /// mana left. Returns them.
    pub(crate) fn end_worn_spells(&self, now: f64) -> Vec<Enchantment> {
        let mut ended = Vec::new();
        let Some(mut state) = self.world() else {
            return ended;
        };
        let Some(session) = state.sessions.get(&self.character) else {
            return ended;
        };
        let working: BTreeSet<u32> = session.item_spells.keys().copied().collect();
        let mut worn = session.details.stats.enchantments.worn().iter();
        if worn.all(|it| working.contains(&it.caster)) {
            return ended;
        }
        state.change_stats(now, self.character, |stats| {
            ended = stats.enchantments.keep_worn(|item| working.contains(&item));
        });
        ended
    }

    /// The spells of items that work on the character.
    pub(crate) fn worn_spells(&self) -> Vec<Enchantment> {
        let state = self.world();
        let session = state
            .as_ref()
            .and_then(|it| it.sessions.get(&self.character));
        session.map_or_else(Vec::new, |it| it.details.stats.enchantments.worn().to_vec())
    }

    /// The spells of an item, if the character wears it, or if someone in sight has it in
    /// their hand. `None` if they don't work.
    pub(crate) fn item_spells(&self, id: u32) -> Option<ItemSpells> {
        let state = self.world()?;
        let own = state.sessions.get(&self.character)?;
        let own_spells = own.item_spells.get(&id);
        let theirs = || {
            let held = self.held_in_sight(&state.sessions, own.body.position(), id);
            held.and_then(|(holder, _)| holder.item_spells.get(&id))
        };
        own_spells.or_else(theirs).cloned()
    }

    /// How much mana an item has left that the character wears, and how much a new one has.
    /// `None` if its spells don't work.
    pub(crate) fn mana_left(&self, now: f64, id: u32) -> Option<(u32, u32)> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let spells = session.item_spells.get(&id)?;
        let age = session.details.age(now)?;
        Some((spells.mana.left(age), spells.max_mana))
    }

    /// The spells of an item, if they work, have this mana from now on.
    pub(crate) fn refill_item(&self, now: f64, id: u32, mana: Mana) {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        let Some(session) = sessions.and_then(|it| it.get_mut(&self.character)) else {
            return;
        };
        let age = session.details.age(now);
        if let Some(spells) = session.item_spells.get_mut(&id) {
            spells.mana = mana;
            let is_low = mana.is_low_at().zip(age).is_none_or(|(at, age)| at <= age);
            spells.knows_low &= is_low;
        }
    }

    /// How many seconds until the player has to hear of an item's mana.
    pub(crate) fn mana_news_in(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let next = session.item_spells.values();
        let next = next.filter_map(ItemSpells::next_news).min()?;
        session.details.time_until(now, next)
    }

    /// What the player has to hear now. The spells of items without mana end.
    pub(crate) fn take_mana_news(&self, now: f64) -> Vec<ManaNews> {
        let mut state = self.world();
        let sessions = state.as_mut().map(|state| &mut state.sessions);
        let session = sessions.and_then(|it| it.get_mut(&self.character));
        let Some((session, age)) = session.and_then(|it| {
            let age = it.details.age(now)?;
            Some((it, age))
        }) else {
            return Vec::new();
        };
        let mut news = Vec::new();
        session.item_spells.retain(|item, spells| {
            if spells.next_news().is_none_or(|at| at > age) {
                return true;
            }
            let is_left = spells.mana.left(age) > 0;
            news.push(ManaNews {
                item: *item,
                name: spells.name.clone(),
                is_out: !is_left,
            });
            spells.knows_low = true;
            is_left
        });
        news
    }
}
