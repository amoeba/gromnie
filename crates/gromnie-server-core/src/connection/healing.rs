//! Using healing kits, on oneself or another player.
//!
//! The messages, their order and the times are what retail servers sent in January 2017,
//! for about 25,000 uses in the captures. What isn't in those is from ACE (`Healer.cs` at
//! 5929bee4). How much a heal gives is in `crate::healing`.
//!
//! TODO: Retail also had kits for stamina and mana.

use std::time::Duration;

use asheron_rs::enums::{PropertyInt, WeenieError, WeenieErrorWithString};

use super::Connection;
use super::errands::Task;
use super::waking::time_left;
use crate::healing::{EXPERT_CHANCE, Healer, Kit, difficulty, limit};
use crate::items::{Item, is_item_id};
use crate::movement::Position;
use crate::skills::{self, Advancement, HEALING};
use crate::world::examine::roll;
use crate::world::healing::Refusal;

// How long it takes, in seconds: medians in the captures.
/// On oneself, of 4,074
const SELF_TIME: f64 = 1.5;
/// The same for someone who's ready to fight, of about 15,900
const SELF_FIGHTING_TIME: f64 = 2.36;
/// On someone else, of 10
const OTHER_TIME: f64 = 2.08;
/// The same for someone who's ready to fight. There are only two of these.
const OTHER_FIGHTING_TIME: f64 = 3.09;

/// A healing kit that someone uses, until it's done.
#[derive(Debug)]
pub(super) struct Healing {
    kit: u32,
    patient: u32,
    healer: Healer,
    from: Position,
    ends_at: f64,
}

impl Healing {
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, OTHER_FIGHTING_TIME)
    }
}

/// As in "for 1 Health point" and "has 19 uses left".
pub(super) fn count(number: u32, what: &str) -> String {
    let ending = if number == 1 { "" } else { "s" };
    format!("{number} {what}{ending}")
}

fn describe_rest(kit: &Item) -> String {
    let name = &kit.stack.definition.name;
    match kit.stack.uses() {
        Some((left, _)) if kit.stack.amount > 0 => {
            format!("Your {name} has {} left.", count(left.into(), "use"))
        }
        _ => format!("Your {name} is used up."),
    }
}

impl Connection {
    /// Use a healing kit on someone, once the character has walked there. Returns `None`
    /// if it isn't one that the character has.
    pub(super) async fn start_healing(&mut self, kit: u32, patient: u32) -> Option<Vec<Vec<u8>>> {
        // Nobody walks there for nothing, and that could end the trade that the kit is in.
        if let Err(refused) = self.healer_with(kit).await? {
            return Some(refused);
        }
        let presence = self.presence.as_ref();
        if let Some(refusal) = presence.and_then(|it| it.refuses_to_heal(patient)) {
            return Some(self.refuse_to_heal(refusal));
        }
        Some(self.go_and_do(Task::Heal { kit, patient }).await)
    }

    /// How good the character is with this kit, or what the client is told if they can't
    /// use it now. `None` if it isn't one that they have.
    async fn healer_with(&mut self, kit_id: u32) -> Option<Result<Healer, Vec<Vec<u8>>>> {
        if !self.has_character() || !is_item_id(kit_id) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        // Whoever uses it on something else finds out about a failure there.
        let inventory = self.load_items(character_id).await?;
        let kit = Kit::of(&inventory.carried(kit_id).ok()?.stack.definition)?;
        if self.is_busy() {
            let mut outputs = self.build_status("You're not ready yet!");
            outputs.extend(self.build_use_done(WeenieError::None));
            return Some(Err(outputs));
        }
        if self.is_traded(kit_id) {
            return Some(Err(self.build_use_done(WeenieError::TradeItemBeingTraded)));
        }
        let healer = self.healer(character_id, kit).await;
        Some(healer.map_err(|reason| self.build_use_done(reason)))
    }

    /// The character is near enough. This checks everything again.
    pub(super) async fn do_start_healing(&mut self, kit: u32, patient: u32) -> Vec<Vec<u8>> {
        let healer = match self.healer_with(kit).await {
            Some(Ok(healer)) => healer,
            Some(Err(refused)) => return refused,
            None => return self.build_use_done(WeenieError::None),
        };
        let mut outputs = self.drain_mailbox();
        let now = (self.now_fn)();
        let presence = self.presence.as_ref();
        let started = presence.and_then(|it| it.start_healing(now, patient));
        let start = match started {
            Some(Ok(start)) => start,
            Some(Err(refusal)) => {
                outputs.extend(self.refuse_to_heal(refusal));
                return outputs;
            }
            None => {
                outputs.extend(self.build_use_done(WeenieError::None));
                return outputs;
            }
        };
        let is_self = patient == self.actor_identity().0;
        let time = match (is_self, start.state.motion.stance.fights()) {
            (true, false) => SELF_TIME,
            (true, true) => SELF_FIGHTING_TIME,
            (false, false) => OTHER_TIME,
            (false, true) => OTHER_FIGHTING_TIME,
        };
        self.healing = Some(Healing {
            kit,
            patient,
            healer,
            from: start.from,
            ends_at: now + time,
        });
        outputs.extend(self.build_own_healing(&start.state, is_self));
        // It says that the attack is over.
        outputs.extend(self.drain_mailbox());
        outputs
    }

    /// How good the character is with this kit, or what to tell the client if they can't
    /// use any.
    async fn healer(&self, character_id: u32, kit: Kit) -> Result<Healer, WeenieError> {
        let stats = self.load_stats(character_id).await?;
        let skill = skills::info(HEALING).and_then(|info| stats.skill_level(info));
        let trained = stats.skills.get(HEALING);
        let (Some(skill), Some(trained)) = (skill, trained) else {
            return Err(WeenieError::YouArentTrainedInHealing);
        };
        Ok(Healer {
            skill,
            is_specialized: trained.advancement == Advancement::Specialized,
            kit,
        })
    }

    fn refuse_to_heal(&mut self, refusal: Refusal) -> Vec<Vec<u8>> {
        let mut outputs = match refusal {
            Refusal::Because(reason) => return self.build_use_done(reason),
            Refusal::OtherKind(name) => {
                let error = WeenieErrorWithString::YouFailToAffectNotSamePKType;
                self.build_error_about(error, &name)
            }
            Refusal::IsHealthy(name) => {
                self.build_error_about(WeenieErrorWithString::IsAtFullHealth, &name)
            }
        };
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }

    /// The motion is over. A lot can have happened in the meantime. Returns what the
    /// client is told.
    pub(super) async fn finish_healing(&mut self, healing: Healing, now: f64) -> Vec<Vec<u8>> {
        match self.heal(&healing, now).await {
            Ok(mut outputs) => {
                outputs.extend(self.build_use_done(WeenieError::None));
                outputs
            }
            Err(reason) => self.build_use_done(reason),
        }
    }

    /// Use the kit once, whether it works or not. Returns what the client is told, or why
    /// nothing changed.
    async fn heal(&mut self, healing: &Healing, now: f64) -> Result<Vec<Vec<u8>>, WeenieError> {
        let failed = WeenieError::ActionCancelled;
        let Healing {
            kit,
            patient,
            healer,
            ..
        } = *healing;
        if self.is_traded(kit) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(failed.clone())?;
        // Retail's answers to this and the next aren't in the captures.
        inventory.carried(kit).map_err(|_| WeenieError::None)?;
        let exchange = inventory.use_once(kit);
        let mut exchange = exchange.map_err(|_| failed.clone())?;

        let _locks = self.lock_items(None).await.ok_or(failed.clone())?;
        let found = self.presence.as_ref().and_then(|it| it.treatment(patient));
        let (helper, treated) = found.ok_or(WeenieError::None)?;
        if helper.has_left(&healing.from) {
            return Ok(self.build_textbox_string("Your movement disrupted healing!"));
        }
        let is_self = patient == character_id;
        let works = roll() < healer.chance(treated.missing, helper.fights);
        let is_expert = roll() < EXPERT_CHANCE;
        let (health, cost) = limit(
            healer.heals(roll(), is_expert),
            treated.missing,
            helper.stamina(),
        );
        if works {
            let own_health = if is_self { treated.healed(health) } else { 0 };
            let vitals = helper.vitals_after(cost, own_health);
            exchange.deal = exchange.deal.restoring(vitals);
        }
        let moved = match self.store.make_deal(character_id, &exchange.deal).await {
            Ok(Some(moved)) => moved,
            other => {
                self.log(&match other {
                    Err(err) => format!("STORE_ERROR make_deal({character_id}): {err}"),
                    Ok(_) => format!("OUTDATED_HEALING by {character_id}"),
                });
                return Err(failed);
            }
        };
        let whom = if is_self { "yourself" } else { &treated.name };
        let presence = self.presence.as_ref();
        let text = if works {
            let gained = presence.map_or(0, |it| it.heal(now, patient, health, cost));
            let expertly = if is_expert { "expertly " } else { "" };
            let points = count(gained, "Health point");
            format!("You {expertly}heal {whom} for {points}.")
        } else {
            if let Some(presence) = presence {
                presence.heal_in_vain(patient);
            }
            format!("You fail to heal {whom}.")
        };
        let (mut outputs, old) =
            self.settle_exchange("Healing", kit, &inventory, &mut exchange, moved);
        let burden = self.flow.load.burden();
        if burden != old.burden() {
            outputs.extend(self.build_item_total(PropertyInt::EncumbranceVal, burden));
        }
        // How much there is of both vitals now.
        outputs.extend(self.drain_mailbox());
        if works && let Some(skill) = skills::info(HEALING) {
            let difficulty = difficulty(treated.missing, helper.fights);
            outputs.extend(self.practice(skill, difficulty).await);
        }
        for kit in &exchange.taken {
            outputs.extend(match kit.stack.amount {
                0 => self.build_item_gone(kit.id),
                _ => self.build_uses(kit),
            });
            let rest = describe_rest(kit);
            outputs.extend(self.build_textbox_string(&format!("{text} {rest}")));
        }
        Ok(outputs)
    }

    /// Another player used a kit on this one.
    pub(super) fn build_healed(&mut self, healer: &str, amount: Option<u32>) -> Vec<Vec<u8>> {
        let text = match amount {
            Some(amount) => {
                let points = count(amount, "Health point");
                format!("{healer} heals you for {points}.")
            }
            None => format!("{healer} fails to heal you."),
        };
        self.build_textbox_string(&text)
    }
}
