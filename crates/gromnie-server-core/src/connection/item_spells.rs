//! Spells that items have, which work while someone wears these.
//!
//! What's here is from retail captures of January 2017, unless it says otherwise.

use std::time::Duration;

use asheron_rs::enums::{
    ChatFragmentType, GameEvent, SkillId, Sound, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameevents::{MagicDispelEnchantment, MagicUpdateEnchantment};

use super::Connection;
use super::enchantments::{layered, to_client};
use super::waking::time_left;
use crate::cloaks::Cloak;
use crate::enchantments::Enchantment;
use crate::experience::CharacterStats;
use crate::items::moves::Inventory;
use crate::items::{Item, Stack};
use crate::skills;
use crate::spells::SpellRecord;
use crate::store::StoreError;
use crate::world::{ItemSpells, ManaNews};

/// How much mana it takes when someone puts the item on, as in ACE too.
const START: u32 = 1;
/// How often retail told a client again how much mana an item has left, in seconds.
const REPEAT: f64 = 5.0;

/// The item whose mana the player looks at, and when the client hears of it again. `None` if
/// its spells use none now.
pub(super) struct WatchedMana {
    item: u32,
    next: Option<f64>,
}

impl WatchedMana {
    pub(super) fn new(item: u32) -> Self {
        Self { item, next: None }
    }

    pub(super) fn repeat(&mut self, now: f64) {
        self.next = Some(now + REPEAT);
    }
}

/// Why the spells of an item don't work.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Trouble {
    Error(WeenieError),
    /// The character isn't good enough at the skill with this name.
    Unskilled(&'static str),
}

/// Whether the spells of an item can work for this character, or why not. `None` if it can't have
/// mana for any. That Arcane Lore comes first is from ACE (`CheckUseRequirements` in
/// `WorldObject_Use.cs`).
pub(super) fn check(stack: &Stack, stats: &CharacterStats) -> Option<Result<(), Trouble>> {
    let (mana, _) = stack.mana()?;
    let definition = &stack.definition;
    let lore = skills::info(SkillId::ArcaneLore as u32);
    let lore = lore.map_or(0, |skill| stats.untrained_level(skill));
    let other = definition.magic_skill.zip(definition.magic_skill_level);
    let other = other.and_then(|(skill, least)| Some((skills::info(skill)?, least)));
    let unskilled = other.filter(|(skill, least)| stats.untrained_level(skill) < *least);
    Some(if lore < definition.difficulty.unwrap_or(0) {
        Err(Trouble::Error(
            WeenieError::YourArcaneLoreIsTooLowToUseMagic,
        ))
    } else if let Some((skill, _)) = unskilled {
        Err(Trouble::Unskilled(skill.name))
    } else if mana == 0 {
        Err(Trouble::Error(WeenieError::ItemDoesntHaveEnoughMana))
    } else {
        Ok(())
    })
}

/// An item as it is once someone put it on, and whether its spells work then.
pub(super) struct PutOn {
    pub(super) stack: Stack,
    pub(super) works: Result<(), Trouble>,
}

impl PutOn {
    /// For a character that has been played for `age` seconds. `None` if it has no spells.
    pub(super) fn new(stack: &Stack, stats: &CharacterStats, age: u32) -> Option<Self> {
        // A wand can also have only one that works when it's used.
        if stack.definition.spells().is_empty() {
            return None;
        }
        if let Err(error) = check(stack, stats)? {
            return Some(Self {
                stack: stack.clone(),
                works: Err(error),
            });
        }
        let (mana, _) = stack.mana()?;
        let mana = mana.saturating_sub(START);
        let stack = stack.with_mana(mana, (mana > 0).then_some(age))?;
        let works = check(&stack, stats)?;
        Some(Self { stack, works })
    }
}

/// A script and its speed, which is how strong it looks.
type Effect = (i32, f32);

/// What there is to see once the spells of an item begin to work.
#[derive(Default)]
pub(super) struct Effects {
    pub(super) on_wearer: Vec<Effect>,
    pub(super) on_item: Vec<Effect>,
}

fn effect_of(spell: &SpellRecord) -> Effect {
    (spell.script as i32, spell.intensity())
}

impl Connection {
    /// Tell the player why the spells of an item don't work.
    pub(super) fn build_trouble(&mut self, trouble: Trouble) -> Vec<Vec<u8>> {
        match trouble {
            Trouble::Error(error) => self.build_error(error),
            Trouble::Unskilled(skill) => {
                let error = WeenieErrorWithString::YourIsTooLowToUseItemMagic;
                self.build_error_about(error, skill)
            }
        }
    }

    /// The spells of an item that someone wears. `None` if they don't work.
    pub(super) async fn item_spells(
        &self,
        item: u32,
        stack: &Stack,
    ) -> Result<Option<ItemSpells>, StoreError> {
        let (mana, max_mana, spells) = if let Some(cloak) = Cloak::of(stack) {
            let Some(spell) = cloak.spell() else {
                return Ok(None);
            };
            (None, 0, vec![spell])
        } else {
            let (Some(mana), Some((_, max_mana))) = (stack.mana_in_use(), stack.mana()) else {
                return Ok(None);
            };
            (Some(mana), max_mana, stack.definition.spells())
        };
        let mut found = ItemSpells {
            name: stack.definition.name.clone(),
            on_item: Vec::new(),
            on_wearer: Vec::new(),
            mana,
            max_mana,
            knows_low: false,
        };
        for id in spells {
            let Some(spell) = self.world.spell(&*self.store, id).await? else {
                continue;
            };
            let change = spell.change();
            if change.works_from_items() {
                found.on_wearer.push(Enchantment::worn(&spell, item));
            } else if change.is_of_protection() {
                found.on_item.push(Enchantment::worn(&spell, item));
            }
        }
        Ok(Some(found))
    }

    /// The items whose spells work for a character that comes back with these on, and that has
    /// earned this much, as `CharacterStats::item_experience`. That uses no mana, and Arcane Lore
    /// doesn't matter anymore, as in ACE.
    pub(super) async fn working_items(
        &self,
        items: &Inventory,
        age: u32,
        earned: u64,
    ) -> Vec<(u32, ItemSpells)> {
        let mut items = items.clone();
        items.count_down(age, (self.now_fn)());
        items.grow_cloak(earned);
        let mut working = Vec::new();
        for item in items.items().iter().filter(|item| item.worn_in().is_some()) {
            if item.stack.mana().is_some_and(|(mana, _)| mana == 0) {
                continue;
            }
            match self.item_spells(item.id, &item.stack).await {
                Ok(spells) => working.extend(spells.map(|spells| (item.id, spells))),
                Err(err) => self.log(&format!("STORE_ERROR spells: {err}")),
            }
        }
        working
    }

    /// How long until the player has to hear of an item's mana.
    pub(super) fn mana_news_in(&self, now: f64) -> Option<Duration> {
        if self.logging_off.is_some() {
            return None;
        }
        let left = self.presence.as_ref()?.mana_news_in(now)?;
        Some(Duration::from_secs_f64(left))
    }

    /// Tell the player which items have little mana left, or none.
    pub(super) fn tell_of_mana(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        if self.mana_news_in(now) != Some(Duration::ZERO) {
            return Vec::new();
        }
        let news = self.presence.as_ref().map(|it| it.take_mana_news(now));
        let mut outputs = self.end_worn_spells();
        for ManaNews { item, name, is_out } in news.unwrap_or_default() {
            let state = if is_out { "out of" } else { "low on" };
            let text = format!("Your {name} is {state} Mana.");
            outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
            if !is_out {
                continue;
            }
            outputs.extend(self.build_sound(Sound::ItemManaDepleted));
            // The bar that the player looks at is empty now, and stays that way.
            let watched = self.watched_mana.as_mut().filter(|it| it.item == item);
            if let Some(watched) = watched {
                watched.next = None;
                outputs.extend(self.build_item_mana(item, Some((0, 1))));
            }
        }
        outputs
    }

    /// How long until a spell runs out that someone cast on an item of the player.
    pub(super) fn item_enchantment_ends_in(&self, now: f64) -> Option<Duration> {
        if self.logging_off.is_some() {
            return None;
        }
        let left = self.presence.as_ref()?.item_enchantment_left(now)?;
        Some(Duration::from_secs_f64(left))
    }

    /// Tell the player which of these spells ran out. Each has a text and a sound, as in the
    /// captures.
    pub(super) async fn tell_of_ended_on_items(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        if self.item_enchantment_ends_in(now) != Some(Duration::ZERO) {
            return Vec::new();
        }
        let ended = self.presence.as_ref().map(|it| it.take_ended_on_items(now));
        let (id, _) = self.actor_identity();
        let mut outputs = Vec::new();
        for (spell, item) in ended.unwrap_or_default() {
            match self.world.spell(&*self.store, spell).await {
                Ok(Some(spell)) => {
                    let text = format!("The spell {} on {item} has expired.", spell.name);
                    outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
                }
                // The operator can have removed it since.
                Ok(None) => {}
                Err(err) => self.log(&format!("STORE_ERROR spells: {err}")),
            }
            outputs.extend(self.build_sound_of(id, Sound::SpellExpire, 1.0));
        }
        outputs
    }

    /// How long until the client hears again how much mana the item has that the player
    /// selected.
    pub(super) fn repeats_mana_in(&self, now: f64) -> Option<Duration> {
        let watched = self.watched_mana.as_ref()?;
        Some(time_left(watched.next?, now, REPEAT))
    }

    /// Tell the client again, if the item's spells still use mana.
    pub(super) fn repeat_mana(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        if self.repeats_mana_in(now) != Some(Duration::ZERO) {
            return Vec::new();
        }
        let Some(watched) = &mut self.watched_mana else {
            return Vec::new();
        };
        watched.next = None;
        let item = watched.item;
        let presence = self.presence.as_ref();
        let Some(mana) = presence.and_then(|it| it.mana_left(now, item)) else {
            return Vec::new();
        };
        watched.repeat(now);
        self.build_item_mana(item, Some(mana))
    }

    /// Tell the client how much mana the item has that the player selected, if it's one of these,
    /// whose mana changed. Retail did that within 5 seconds, for any item with mana.
    pub(super) fn build_watched_mana(&mut self, changed: &[Item]) -> Vec<Vec<u8>> {
        let watched = self.watched_mana.as_ref();
        let item = watched.and_then(|it| changed.iter().find(|item| item.id == it.item));
        item.map_or_else(Vec::new, |item| {
            self.build_item_mana(item.id, item.stack.mana())
        })
    }

    /// The spells of an item that the character just put on work from now on. Returns what the
    /// client is told about those that work on the character, and what there is to see
    /// afterwards. A spell that a stronger one surpasses shows its effect too, as in retail.
    pub(super) async fn begin_item_spells(
        &mut self,
        id: u32,
        spells: ItemSpells,
    ) -> (Vec<Vec<u8>>, Effects) {
        let now = (self.now_fn)();
        let mut effects = Effects::default();
        for spell in &spells.on_item {
            match self.world.spell(&*self.store, spell.spell).await {
                Ok(spell) => effects.on_item.extend(spell.as_ref().map(effect_of)),
                Err(err) => self.log(&format!("STORE_ERROR spells: {err}")),
            }
        }
        let (name, on_wearer) = (spells.name.clone(), spells.on_wearer.clone());
        let mut begun = Vec::new();
        if let Some(presence) = &self.presence {
            presence.begin_item_spells(id, spells);
            begun = presence.enchant_wearer(now, on_wearer);
        }
        let watched = self.watched_mana.as_mut().filter(|it| it.item == id);
        if let Some(watched) = watched {
            watched.repeat(now);
        }
        let mut outputs = Vec::new();
        for (enchantment, standing) in begun {
            let content = MagicUpdateEnchantment {
                enchantment: to_client(&enchantment, 0),
            };
            outputs.extend(self.build_event(GameEvent::MagicUpdateEnchantment, &content));
            match self.world.spell(&*self.store, enchantment.spell).await {
                Ok(Some(spell)) => {
                    effects.on_wearer.push(effect_of(&spell));
                    let suffix = self.describe_standing(&spell, standing).await;
                    let text = format!("{name} cast {} on you{suffix}", spell.name);
                    outputs.extend(self.build_typed_textbox_string(&text, ChatFragmentType::Magic));
                }
                // The operator can have removed it since.
                Ok(None) => {}
                Err(err) => self.log(&format!("STORE_ERROR spells: {err}")),
            }
        }
        (outputs, effects)
    }

    /// Show the effects of an item's spells on whoever put it on, to everyone near too. In the
    /// captures, they came right after the message that the item is worn: 8,126 of 8,779
    /// times.
    pub(super) fn show_on_wearer(&mut self, effects: &Effects) -> Vec<Vec<u8>> {
        let (character_id, _) = self.actor_identity();
        let mut outputs = Vec::new();
        for (script, speed) in &effects.on_wearer {
            outputs.extend(self.build_script(character_id, *script, *speed));
            if let Some(presence) = &self.presence {
                presence.show_effect(*script, *speed);
            }
        }
        outputs
    }

    /// Show those on the item itself. Only its owner's client was told in the captures.
    pub(super) fn build_effects_on_item(&mut self, id: u32, effects: &Effects) -> Vec<Vec<u8>> {
        let scripts = effects.on_item.iter();
        scripts
            .flat_map(|(script, speed)| self.build_script(id, *script, *speed))
            .collect()
    }

    /// End the spells of items that the character doesn't wear anymore, or that have no mana
    /// left. Retail told the client before anything else about that, and the player nothing.
    pub(super) fn end_worn_spells(&mut self) -> Vec<Vec<u8>> {
        let now = (self.now_fn)();
        let ended = self.presence.as_ref().map(|it| it.end_worn_spells(now));
        let mut outputs = Vec::new();
        for spell in ended.unwrap_or_default() {
            let content = MagicDispelEnchantment {
                spell_id: layered(spell.spell, spell.layer),
            };
            outputs.extend(self.build_event(GameEvent::MagicDispelEnchantment, &content));
        }
        outputs
    }

    /// Add the spells of what a character wears to its stats from the store, which doesn't know
    /// them. It can be that of another player.
    pub(super) fn add_worn_spells(&self, character_id: u32, stats: &mut CharacterStats) {
        let worn = self.world.worn_spells(character_id);
        stats.enchantments.set_worn(worn);
    }
}
