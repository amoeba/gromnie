//! Eating and drinking what the character carries, potions too.
//!
//! All of this is what retail servers sent in January 2017, for about 1,500 meals in
//! the captures. ACE does the same (`Player.ApplyConsumable` and `Food.cs`), except that
//! it has another motion for drinks: retail had none of 1,423.
//!
//! TODO: Retail also had food that casts a spell, or that takes something.

use std::time::Duration;

use asheron_rs::enums::{CurVitalId, PropertyInt, Sound, WeenieError};

use super::Connection;
use super::waking::time_left;
use crate::items::{Definition, is_item_id};

// How long each part takes, in seconds: medians of at least 570 in the captures.
/// Putting the hands down, for someone who's ready to fight.
const LOWER_TIME: f64 = 0.58;
const EAT_TIME: f64 = 0.76;
/// Standing up straight again.
const REST_TIME: f64 = 0.75;
/// Getting ready to fight again.
const RAISE_TIME: f64 = 0.59;

/// What a character eats or drinks, until it's done.
#[derive(Debug)]
pub(super) struct Meal {
    stage: Stage,
    ends_at: f64,
}

#[derive(Debug)]
enum Stage {
    /// These are the ID of the item.
    Lowers(u32),
    Eats(u32),
    /// These are what the client is told in the end.
    Rests(WeenieError),
    Raises(WeenieError),
}

impl Stage {
    fn lasts(&self) -> f64 {
        match self {
            Self::Lowers(_) => LOWER_TIME,
            Self::Eats(_) => EAT_TIME,
            Self::Rests(_) => REST_TIME,
            Self::Raises(_) => RAISE_TIME,
        }
    }
}

impl Meal {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, self.stage.lasts())
    }
}

/// What something does for whoever eats or drinks it.
struct Food {
    /// The place of the vital among the three.
    vital: usize,
    vital_name: &'static str,
    amount: u32,
    sound: Sound,
}

impl Food {
    /// `None` if nobody can eat it, or if it isn't known what it does.
    fn of(definition: &Definition) -> Option<Self> {
        let (vital, vital_name) = match CurVitalId::try_from(definition.vital?).ok()? {
            CurVitalId::CurrentHealth => (0, "health"),
            CurVitalId::CurrentStamina => (1, "stamina"),
            CurVitalId::CurrentMana => (2, "mana"),
        };
        let sound = definition.use_sound;
        Some(Self {
            vital,
            vital_name,
            amount: definition.restores?,
            // As in ACE. Retail had it for apples and bread too.
            sound: sound.map_or(Some(Sound::Eat1), |it| Sound::try_from(it as i32).ok())?,
        })
    }
}

impl Connection {
    /// Start to eat or drink something. Returns `None` if it isn't food that the
    /// character has.
    pub(super) async fn start_meal(&mut self, id: u32) -> Option<Vec<Vec<u8>>> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        let Some(inventory) = self.load_items(character_id).await else {
            return Some(self.build_use_done(WeenieError::ActionCancelled));
        };
        Food::of(&inventory.carried(id).ok()?.stack.definition)?;
        if self.is_busy() {
            let mut outputs = self.build_error(WeenieError::YoureTooBusy);
            outputs.extend(self.build_use_done(WeenieError::None));
            return Some(outputs);
        }
        if self.is_traded(id) {
            return Some(self.build_use_done(WeenieError::TradeItemBeingTraded));
        }
        let now = (self.now_fn)();
        let started = self.presence.as_ref().and_then(|it| it.start_meal(now));
        Some(match started {
            Some(Ok(true)) => {
                self.take_time(Stage::Lowers(id), now);
                // The client stops walking when it's told about the stance.
                let mut outputs = self.forget_errand();
                outputs.extend(self.drain_mailbox());
                outputs
            }
            Some(Ok(false)) => self.eat(id, now),
            Some(Err(reason)) => self.build_use_done(reason),
            None => self.build_use_done(WeenieError::None),
        })
    }

    fn take_time(&mut self, stage: Stage, now: f64) {
        self.meal = Some(Meal {
            ends_at: now + stage.lasts(),
            stage,
        });
    }

    fn eat(&mut self, id: u32, now: f64) -> Vec<Vec<u8>> {
        self.take_time(Stage::Eats(id), now);
        // The client stops walking for the motion.
        let mut outputs = self.forget_errand();
        if let Some(state) = self.presence.as_ref().and_then(|it| it.eat(now)) {
            outputs.extend(self.build_own_motion(&state.motion, &state));
        }
        outputs
    }

    /// One part of the meal is over. Returns what the client is told.
    pub(super) async fn go_on_eating(&mut self, meal: Meal, now: f64) -> Vec<Vec<u8>> {
        match meal.stage {
            Stage::Lowers(id) => self.eat(id, now),
            Stage::Eats(id) => {
                let state = self.presence.as_ref().and_then(|it| it.stop_eating(now));
                let mut outputs =
                    state.map_or_else(Vec::new, |it| self.build_own_motion(&it.motion, &it));
                let result = match self.swallow(id).await {
                    Ok(swallowed) => {
                        outputs.extend(swallowed);
                        WeenieError::None
                    }
                    Err(reason) => reason,
                };
                self.take_time(Stage::Rests(result), now);
                outputs
            }
            Stage::Rests(result) => {
                if self.presence.as_ref().is_some_and(|it| it.end_meal(now)) {
                    self.take_time(Stage::Raises(result), now);
                    let mut outputs = self.forget_errand();
                    outputs.extend(self.drain_mailbox());
                    return outputs;
                }
                let mut outputs = self.drain_mailbox();
                outputs.extend(self.build_use_done(result));
                outputs
            }
            Stage::Raises(result) => self.build_use_done(result),
        }
    }

    /// Use up one of what the character ate, for what it restores. A lot can have
    /// happened to it in the meantime. Returns what the client is told, in retail's
    /// order, or why nothing changed.
    async fn swallow(&mut self, id: u32) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        // Retail's answer isn't in the captures.
        let item = inventory.carried(id).map_err(|_| WeenieError::None)?;
        let definition = item.stack.definition.clone();
        let food = Food::of(&definition).ok_or(failed.clone())?;
        let exchange = inventory.hand_in(Some(id), &[]);
        let mut exchange = exchange.map_err(|_| failed.clone())?;

        let _locks = self.lock_items(None).await.ok_or(failed.clone())?;
        let presence = self.presence.as_ref();
        let vitals = presence.and_then(|it| it.vitals_with(food.vital, food.amount));
        let deal = exchange.deal.restoring(vitals.ok_or(failed.clone())?);
        exchange.deal = deal;
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_MEAL of {character_id}"),
                });
                return Err(failed);
            }
        };
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let gained = presence.and_then(|it| it.restore(now, food.vital, food.amount));
        if let Some(presence) = presence {
            presence.sound(food.sound.clone());
        }
        let (received, old) = self.settle_exchange("Meal", id, &inventory, &mut exchange, moved);
        let gained = gained.unwrap_or(0);
        // How much there is of the vital now.
        let mut outputs = self.drain_mailbox();
        outputs.extend(received);
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        let (gone, left): (Vec<_>, Vec<_>) = exchange
            .taken
            .iter()
            .partition(|item| item.stack.amount == 0);
        for item in left {
            outputs.extend(self.build_stack_size(item));
        }
        let (name, vital) = (&definition.name, food.vital_name);
        outputs.extend(self.build_textbox_string(&format!(
            "The {name} restores {gained} points of your {vital}."
        )));
        outputs.extend(self.build_sound(food.sound));
        for item in gone {
            outputs.extend(self.build_item_gone(item.id));
        }
        Ok(outputs)
    }
}
