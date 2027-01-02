//! The items whose spells work, as someone wears them, and the mana that this takes.

use std::collections::BTreeSet;

use super::enchantments::clock;
use super::{Presence, Session, World};
use crate::enchantments::{Enchantment, Enchantments, Standing};
use crate::items::enchanted::Enchanted;
use crate::items::{Item, Mana, Stack};

/// An item whose spells work. For a cloak, that's the one of its set.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ItemSpells {
    /// The item's name.
    pub(crate) name: String,
    /// Those of its spells that do something to the item itself.
    pub(crate) on_item: Vec<Enchantment>,
    /// Those that work on whoever wears it.
    pub(crate) on_wearer: Vec<Enchantment>,
    /// `None` if they use none, as with a cloak.
    pub(crate) mana: Option<Mana>,
    /// How much a new one has.
    pub(crate) max_mana: u32,
    /// Whether the player knows that there isn't much mana left.
    pub(crate) knows_low: bool,
}

impl ItemSpells {
    /// When the player has to hear of its mana, as how long the character has been played.
    fn next_news(&self) -> Option<u32> {
        let mana = self.mana?;
        let low = mana.is_low_at().filter(|_| !self.knows_low);
        low.or(mana.runs_out_at())
    }
}

/// The spells that someone cast on an item, and its name.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct OnItem {
    name: String,
    spells: Enchanted,
}

impl OnItem {
    /// With the item's ID. `None` if there are no such spells.
    pub(super) fn of(item: &Item) -> Option<(u32, Self)> {
        let on_item = Self {
            name: item.stack.definition.name.clone(),
            spells: item.stack.enchanted()?.clone(),
        };
        Some((item.id, on_item))
    }
}

impl Session {
    /// What works on one of the character's items: its own spells while they work, and those that
    /// someone cast on it.
    pub(super) fn spells_on(&self, now: f64, item: u32) -> Enchantments {
        let cast = self.enchanted.get(&item).zip(self.details.age(now));
        let cast = cast.map_or(Vec::new(), |(it, age)| it.spells.at(age));
        let own = self.item_spells.get(&item);
        Enchantments::of_item(cast, own.map_or(Vec::new(), |it| it.on_item.clone()))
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

    /// The spells of items that work on a character. None if it isn't in the world.
    pub(crate) fn worn_spells(&self, character: u32) -> Vec<Enchantment> {
        let state = self.lock();
        let stats = state.sessions.get(&character).map(|it| &it.details.stats);
        stats.map_or_else(Vec::new, |it| it.enchantments.worn().to_vec())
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

    /// Whether the spells of this item work, as the character wears it.
    pub(crate) fn has_working_spells(&self, id: u32) -> bool {
        let state = self.world();
        let session = state
            .as_ref()
            .and_then(|it| it.sessions.get(&self.character));
        session.is_some_and(|it| it.item_spells.contains_key(&id))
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

    /// What works on an item that the player may examine, whoever has it.
    pub(crate) fn spells_on(&self, now: f64, id: u32, stack: &Stack) -> Enchantments {
        let state = self.world();
        let mut sessions = state.iter().flat_map(|state| state.sessions.values());
        let has_it = |session: &&Session| {
            session.item_spells.contains_key(&id) || session.enchanted.contains_key(&id)
        };
        match sessions.find(has_it) {
            Some(owner) => owner.spells_on(now, id),
            // Nobody carries it.
            None => {
                let cast = stack.enchanted().map_or(Vec::new(), |it| it.at(clock(now)));
                Enchantments::of_item(cast, Vec::new())
            }
        }
    }

    /// The spells that the item of a character has itself, and that work on it now.
    pub(crate) fn own_spells_on(&self, owner: u32, item: u32) -> Vec<Enchantment> {
        let state = self.world();
        let owner = state.as_ref().and_then(|it| it.sessions.get(&owner));
        let spells = owner.and_then(|it| it.item_spells.get(&item));
        spells.map_or(Vec::new(), |it| it.on_item.clone())
    }

    /// Someone cast a spell on these items of a character, which is stored now.
    pub(crate) fn enchant_items(&self, owner: u32, items: &[Item]) {
        let mut state = self.world();
        let owner = state.as_mut().and_then(|it| it.sessions.get_mut(&owner));
        let Some(owner) = owner else {
            return;
        };
        for item in items {
            owner.enchanted.extend(OnItem::of(item));
            owner.update_held(item);
        }
    }

    /// How many pieces of armor and clothes someone wears, and shields, for what a spell on all of
    /// them costs. Cloaks don't count, as no spell works on them: it's the same in ACE
    /// (`CalculateManaUsage` in `Creature_Magic.cs`). `None` if they aren't a player in the world.
    pub(crate) fn pieces_worn_by(&self, player: u32) -> Option<u32> {
        let state = self.world()?;
        Some(state.sessions.get(&player)?.vestments.len() as u32)
    }

    /// How many seconds until a spell runs out that someone cast on an item of the character.
    pub(crate) fn item_enchantment_left(&self, now: f64) -> Option<f64> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let ends = session.enchanted.values();
        let ends = ends.filter_map(|it| it.spells.next_end(session.heard_until));
        session.details.time_until(now, ends.min()?.into())
    }

    /// The numbers of those that ran out since the player last heard of that, and the names of
    /// the items. The store forgets them once something else about the item changes.
    pub(crate) fn take_ended_on_items(&self, now: f64) -> Vec<(u16, String)> {
        let mut state = self.world();
        let session = state
            .as_mut()
            .and_then(|it| it.sessions.get_mut(&self.character));
        let Some((session, age)) = session.and_then(|it| {
            let age = it.details.age(now)?;
            Some((it, age))
        }) else {
            return Vec::new();
        };
        let from = session.heard_until;
        session.heard_until = from.max(age);
        let items = session.enchanted.values();
        let ended = items.flat_map(|it| {
            let spells = it.spells.ended(from, age).into_iter();
            spells.map(|spell| (spell, it.name.clone()))
        });
        ended.collect()
    }

    /// How much mana an item has left that the character wears, and how much a new one has.
    /// `None` if its spells don't work.
    pub(crate) fn mana_left(&self, now: f64, id: u32) -> Option<(u32, u32)> {
        let state = self.world()?;
        let session = state.sessions.get(&self.character)?;
        let spells = session.item_spells.get(&id)?;
        let age = session.details.age(now)?;
        Some((spells.mana?.left(age), spells.max_mana))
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
            spells.mana = Some(mana);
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
        session.details.time_until(now, next.into())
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
            let is_left = spells.mana.is_none_or(|mana| mana.left(age) > 0);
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
