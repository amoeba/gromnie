//! Fighting with bare hands: what players ask for, and what they see and hear.
//! `world::fights` decides what happens.
//!
//! All of this is what retail servers sent in January 2017.

use asheron_rs::enums::{
    AttackConditionsMask, AttackHeight, CharacterOptions1, CombatMode, DamageType, GameEvent,
    PropertyInt, Sound, WeenieError,
};
use asheron_rs::gameactions::{CombatChangeCombatMode, CombatTargetedMeleeAttack};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleCommenceAttackEvent, CombatHandleEvasionAttackerNotificationEvent,
};

use super::Connection;
use super::items::parse;
use crate::experience::CharacterStats;
use crate::world::fights::Fight;

/// The number of the option to attack until the player stops, from ACE's
/// CharacterOption.
const REPEAT_ATTACKS: u32 = 0x00;

/// How loud a hit is, and the wound that it makes.
const HIT_VOLUME: f32 = 0.5;
const WOUND_VOLUME: f32 = 1.0;

/// The first of ACE's `PlayScript`s for blood, `SplatterLowLeftBack`. asheron-rs has
/// no names for these. There are four for each height, from low to high: left back,
/// left front, right back and right front.
const SPLATTER: i32 = 0x5B;

/// The first set of all of a player's options, with only the one about attacks.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(CharacterOptions1::AUTO_REPEAT_ATTACK, !stats.attacks_once);
    all
}

/// The script for blood where something was hit from this side.
fn splatter(height: &AttackHeight, [is_right, is_front]: [bool; 2]) -> i32 {
    let height = match height {
        AttackHeight::Low => 0,
        AttackHeight::Medium => 4,
        AttackHeight::High => 8,
    };
    SPLATTER + height + i32::from(is_right) * 2 + i32::from(is_front)
}

impl Connection {
    /// Get ready to fight, or stop that. Only bare hands can fight. Returns what the
    /// client is told.
    pub(super) fn handle_combat_mode(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(CombatChangeCombatMode { mode }) = parse(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_COMBAT_MODE size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if self.turning.is_some() && mode != CombatMode::NON_COMBAT {
            if let Some(presence) = &self.presence {
                presence.stay_calm();
            }
            let mut outputs = self.drain_mailbox();
            outputs.extend(self.build_error(WeenieError::YoureTooBusy));
            return outputs;
        }
        let now = (self.now_fn)();
        // The client only asks for the other modes with something in hand, which
        // `change_stance` refuses too.
        if let Some(presence) = &self.presence {
            presence.change_stance(now, mode != CombatMode::NON_COMBAT);
        }
        self.drain_mailbox()
    }

    pub(super) fn handle_attack(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let attack: Option<CombatTargetedMeleeAttack> = parse(action_data);
        let Some(attack) = attack else {
            self.log(&format!("UNPARSEABLE_ATTACK size={}", action_data.len()));
            return Vec::new();
        };
        let now = (self.now_fn)();
        if let Some(presence) = &self.presence {
            presence.attack(now, attack.object_id.0, attack.height, attack.power);
        }
        self.drain_mailbox()
    }

    pub(super) fn handle_cancel_attack(&mut self) -> Vec<Vec<u8>> {
        if let Some(presence) = &self.presence {
            presence.stop_attacking();
        }
        self.drain_mailbox()
    }

    /// Change the option to attack until the player stops, if it's that one. Returns
    /// whether it is.
    pub(super) async fn handle_attack_option(&self, option: u32, on: bool) -> bool {
        if option == REPEAT_ATTACKS {
            self.repeat_attacks(on).await;
        }
        option == REPEAT_ATTACKS
    }

    pub(super) async fn set_attack_option(&self, all: CharacterOptions1) {
        self.repeat_attacks(all.contains(CharacterOptions1::AUTO_REPEAT_ATTACK))
            .await;
    }

    async fn repeat_attacks(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.attack_once(!on)) {
            self.save(|stats| stats.attacks_once = !on).await;
        }
    }

    /// Tell the client what happened in a fight.
    pub(super) fn build_fight(&mut self, fight: Fight) -> Vec<Vec<u8>> {
        match fight {
            Fight::Stance { state, is_forced } => {
                let mut outputs = self.build_own_stance(&state);
                if is_forced {
                    // The client has its own idea of the mode otherwise. It takes over
                    // this property when it changes (`OnQualityChanged` in
                    // CombatSystem.c of the client from September 2013, in
                    // Mag-nus/acclient-AI-RE at 6d74cf5).
                    let mode = match state.motion.fights {
                        true => CombatMode::MELEE,
                        false => CombatMode::NON_COMBAT,
                    };
                    let mode = mode.bits() as i32;
                    outputs.extend(self.build_item_total(PropertyInt::CombatMode, mode));
                }
                outputs
            }
            Fight::Approach {
                by,
                state,
                target,
                at,
            } => self.build_approach(by, &state, target, &at),
            Fight::Swing(strike) => self.build_swing(&strike),
            Fight::Began => self.build_event(
                GameEvent::CombatHandleCommenceAttackEvent,
                &CombatHandleCommenceAttackEvent {},
            ),
            Fight::Hit {
                name,
                damage,
                share,
                is_critical,
            } => self.build_event(
                GameEvent::CombatHandleAttackerNotificationEvent,
                &CombatHandleAttackerNotificationEvent {
                    defender_name: name,
                    type_: DamageType::BLUDGEONING,
                    damage_percent: share,
                    damage,
                    critical: is_critical,
                    attack_conditions: AttackConditionsMask::empty(),
                },
            ),
            Fight::Health { monster, share } => self.build_health(monster, share),
            Fight::Missed(defender_name) => self.build_event(
                GameEvent::CombatHandleEvasionAttackerNotificationEvent,
                &CombatHandleEvasionAttackerNotificationEvent { defender_name },
            ),
            Fight::Done(reason) => {
                let number = reason.map_or(0, |reason| reason as u32);
                self.build_event(
                    GameEvent::CombatHandleAttackDoneEvent,
                    &CombatHandleAttackDoneEvent { number },
                )
            }
            Fight::Struck {
                target,
                height,
                side,
                is_wound,
            } => {
                let mut outputs = self.build_sound_of(target, Sound::HitFlesh1, HIT_VOLUME);
                outputs.extend(self.build_script(target, splatter(&height, side)));
                if is_wound {
                    // Retail had another one for each kind of damage.
                    outputs.extend(self.build_sound_of(target, Sound::Wound2, WOUND_VOLUME));
                }
                outputs
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_have_the_numbers_of_retail_captures() {
        assert_eq!(
            GameEvent::CombatHandleAttackerNotificationEvent as u32,
            0x1B1
        );
        assert_eq!(
            GameEvent::CombatHandleEvasionAttackerNotificationEvent as u32,
            0x1B3
        );
        assert_eq!(GameEvent::CombatHandleAttackDoneEvent as u32, 0x1A7);
        assert_eq!(GameEvent::CombatHandleCommenceAttackEvent as u32, 0x1B8);
        assert_eq!(Sound::HitFlesh1 as u32, 0x30);
        assert_eq!(Sound::Wound2 as u32, 0xD);
        assert_eq!(PropertyInt::CombatMode as u32, 40);
        assert_eq!(DamageType::BLUDGEONING.bits(), 4);
    }

    #[test]
    fn blood_flies_from_where_the_hit_was() {
        // In a capture, a low hit from behind and the left had 0x5B.
        assert_eq!(splatter(&AttackHeight::Low, [false, false]), 0x5B);
        assert_eq!(splatter(&AttackHeight::Medium, [true, false]), 0x61);
        assert_eq!(splatter(&AttackHeight::High, [true, true]), 0x66);
    }
}
