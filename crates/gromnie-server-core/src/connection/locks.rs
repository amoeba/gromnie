//! Picking the locks of doors and chests. Keys are in `chests`.
//!
//! The messages and their order are what retail servers sent in January 2017, for 833 uses of
//! lockpicks in the captures. There was no gesture, and the answer came at once.

use asheron_rs::enums::{PropertyInt, WeenieError};

use super::Connection;
use super::errands::Task;
use super::healing::count;
use crate::items::is_item_id;
use crate::items::moves::Inventory;
use crate::lockpicks::{self, STAMINA_COST};
use crate::skills::{self, LOCKPICK};
use crate::world::errands::Goal;
use crate::world::examine::roll;
use crate::world::locks::Lock;

/// What someone needs to pick a lock.
struct Attempt {
    inventory: Inventory,
    /// The character's skill, with what the lockpick adds.
    skill: u32,
    lock: Lock,
}

impl Connection {
    /// Use a lockpick on something, once the character has walked there. Returns `None` if it
    /// isn't a lockpick that the character has.
    pub(super) async fn start_picking(&mut self, lockpick: u32, on: u32) -> Option<Vec<Vec<u8>>> {
        // Nobody walks there for nothing.
        if let Err(reason) = self.attempt_with(lockpick, on).await? {
            return Some(self.build_use_done(reason));
        }
        Some(self.go_and_do(Task::Pick { lockpick, on }).await)
    }

    /// What the character needs to try it now, or why they can't. `None` if it isn't a lockpick
    /// that they have.
    async fn attempt_with(&self, lockpick: u32, on: u32) -> Option<Result<Attempt, WeenieError>> {
        if !self.has_character() || !is_item_id(lockpick) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        // Whoever uses something else finds out about a failure there.
        let inventory = self.load_items(character_id).await?;
        let definition = &inventory.carried(lockpick).ok()?.stack.definition;
        let bonus = lockpicks::bonus(definition)?;
        if self.is_busy() {
            return Some(Err(WeenieError::YoureTooBusy));
        }
        if self.is_traded(lockpick) {
            return Some(Err(WeenieError::TradeItemBeingTraded));
        }
        let stats = match self.load_stats(character_id).await {
            Ok(stats) => stats,
            Err(reason) => return Some(Err(reason)),
        };
        let Some(skill) = lockpicks::skill(&stats) else {
            return Some(Err(WeenieError::YouArentTrainedInLockpicking));
        };
        let lock = self.presence.as_ref()?.lock_of(on);
        Some(lock.map(|lock| Attempt {
            inventory,
            skill: skill.saturating_add(bonus),
            lock,
        }))
    }

    /// The character is near enough. This checks everything again.
    pub(super) async fn do_pick(&mut self, lockpick: u32, on: u32) -> Vec<Vec<u8>> {
        match self.pick(lockpick, on).await {
            Ok(outputs) => outputs,
            Err(reason) => self.build_use_done(reason),
        }
    }

    /// Use the lockpick once, whether it works or not. Returns what the client is told, or why
    /// nothing changed.
    async fn pick(&mut self, lockpick: u32, on: u32) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let (character_id, _) = self.actor_identity();
        // Nobody else can pick the same lock in the meantime.
        let _locks = self.lock_items(Some(on)).await.ok_or(failed.clone())?;
        let attempt = self.attempt_with(lockpick, on).await;
        let Attempt {
            inventory,
            skill,
            lock,
        } = attempt.ok_or(WeenieError::None)??;
        let presence = self.presence.as_ref();
        let progress = presence.and_then(|it| it.progress_to(Goal::Use(on)));
        if !progress.is_some_and(|it| it.is_enough) {
            return Err(WeenieError::YouHaveMovedTooFar);
        }
        let exchange = inventory.use_once(lockpick);
        let mut exchange = exchange.map_err(|_| WeenieError::YouCannotUseThatItem)?;
        let vitals = presence.and_then(|it| it.vitals_without(STAMINA_COST));
        exchange.deal = exchange.deal.restoring(vitals.ok_or(failed.clone())?);
        let works = roll() < skills::chance(skill, lock.resistance);
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_LOCKPICK of {character_id}"),
                });
                return Err(failed);
            }
        };
        let now = (self.now_fn)();
        if let Some(presence) = &self.presence {
            presence.tire(now, STAMINA_COST);
        }
        let mut outputs = self.drain_mailbox();
        if works && let Some(skill) = skills::info(LOCKPICK) {
            outputs.extend(self.practice(skill, lock.resistance).await);
        }
        let (told, old) = self.settle_exchange("Lockpicking", on, &inventory, &mut exchange, moved);
        outputs.extend(told);
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        for used in &exchange.taken {
            let is_gone = used.stack.amount == 0;
            let left = used.stack.uses().filter(|_| !is_gone).map(|(left, _)| left);
            outputs.extend(self.build_textbox_string(&describe(lock.is_locked, works, left)));
            outputs.extend(self.build_use_done(WeenieError::None));
            outputs.extend(if is_gone {
                self.build_item_gone(used.id)
            } else {
                self.build_uses(used)
            });
        }
        // What the player just read, even if the lock changed in the meantime
        let is_locked = works.then_some(!lock.is_locked);
        let presence = self.presence.as_ref();
        let heard = presence.map(|it| it.pick(now, on, is_locked));
        // How the lock is now
        outputs.extend(self.drain_mailbox());
        if let Some((by, sound)) = heard {
            outputs.extend(self.build_sound_of(by, sound, 1.0));
        }
        Ok(outputs)
    }
}

/// What the player reads. The spaces are also from the captures.
fn describe(was_locked: bool, works: bool, left: Option<u16>) -> String {
    let state = match was_locked == works {
        true => "unlocked",
        false => "locked",
    };
    let result = match works {
        true => {
            format!("You have successfully picked the lock!  It is now {state}.\n Your lockpicks")
        }
        false => {
            format!("You have failed to pick the lock.  It is still {state}.  Your lockpicks")
        }
    };
    match left {
        Some(left) => format!("{result} have {} left.", count(left.into(), "use")),
        None => format!("{result} are used up."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_result_has_the_text_that_retail_had() {
        let cases = [
            (
                (true, true, Some(19)),
                "You have successfully picked the lock!  It is now unlocked.\n Your lockpicks have 19 uses left.",
            ),
            (
                (true, false, Some(1)),
                "You have failed to pick the lock.  It is still locked.  Your lockpicks have 1 use left.",
            ),
            (
                (false, true, None),
                "You have successfully picked the lock!  It is now locked.\n Your lockpicks are used up.",
            ),
            (
                (false, false, Some(2)),
                "You have failed to pick the lock.  It is still unlocked.  Your lockpicks have 2 uses left.",
            ),
        ];
        for ((was_locked, works, left), text) in cases {
            assert_eq!(describe(was_locked, works, left), text);
        }
    }
}
