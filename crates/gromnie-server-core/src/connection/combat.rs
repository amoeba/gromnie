//! Fighting: what players ask for, and what they see and hear.
//! `world::fights` decides what happens.
//!
//! All of this is what retail servers sent in January 2017.

use asheron_rs::enums::{
    AttackConditionsMask, AttackHeight, CharacterOptions1, ChatFragmentType, CombatMode,
    DamageType, GameEvent, GameMessageGroup, PropertyInt, S2CMessage, Sound, WeenieError,
};
use asheron_rs::gameactions::{
    CombatChangeCombatMode, CombatTargetedMeleeAttack, CombatTargetedMissileAttack,
};
use asheron_rs::gameevents::{
    CombatHandleAttackDoneEvent, CombatHandleAttackerNotificationEvent,
    CombatHandleCommenceAttackEvent, CombatHandleDefenderNotificationEvent,
    CombatHandleEvasionAttackerNotificationEvent, CombatHandleEvasionDefenderNotificationEvent,
    CombatHandleVictimNotificationEventOther, CombatHandleVictimNotificationEventSelf,
};
use asheron_rs::messages::s2c::CombatHandlePlayerDeathEvent;
use asheron_rs::types::ObjectId;

use super::Connection;
use super::items::parse;
use crate::combat::{SPARK_SPEED, spark, splatter};
use crate::experience::CharacterStats;
use crate::protocol::encode_message;
use crate::world::fights::Fight;
use crate::world::player_deaths::{Fall, LastWords};

/// The number of the option to attack until the player stops, from ACE's
/// CharacterOption.
const REPEAT_ATTACKS: u32 = 0x00;

/// How loud a hit is.
const HIT_VOLUME: f32 = 0.5;

/// ACE's `PlayScript.ShieldUpBlue`, which asheron-rs has no name for. The captures have
/// it too, whenever the lifestone protected a player.
const SHIELD: i32 = 0x33;

/// The first set of all of a player's options, with only the one about attacks.
pub(super) fn to_client_options(stats: &CharacterStats) -> CharacterOptions1 {
    let mut all = CharacterOptions1::empty();
    all.set(CharacterOptions1::AUTO_REPEAT_ATTACK, !stats.attacks_once);
    all
}

/// What someone says who gets such a wound. That's as in the captures, and in ACE
/// (`TakeDamage` in `Player_Combat.cs`).
fn wound_sound(kind: &DamageType) -> Sound {
    let elements = DamageType::COLD | DamageType::FIRE | DamageType::ACID | DamageType::ELECTRIC;
    if elements.contains(*kind) {
        Sound::Wound1
    } else if *kind == DamageType::BLUDGEONING {
        Sound::Wound2
    } else {
        Sound::Wound3
    }
}

impl Connection {
    /// Get ready to fight, or stop that. Returns what the client is told.
    pub(super) fn handle_combat_mode(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let Some(CombatChangeCombatMode { mode }) = parse(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_COMBAT_MODE size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        if self.is_falling() {
            return self.build_error(WeenieError::YoureTooBusy);
        }
        let now = (self.now_fn)();
        if self.is_occupied() && mode != CombatMode::NON_COMBAT {
            if let Some(presence) = &self.presence {
                presence.stay_calm(now);
            }
            let mut outputs = self.drain_mailbox();
            outputs.extend(self.build_error(WeenieError::YoureTooBusy));
            return outputs;
        }
        // The client stops walking when it's told about the stance.
        let mut outputs = self.end_errand();
        if let Some(presence) = &self.presence {
            presence.change_stance(now, mode);
        }
        outputs.extend(self.drain_mailbox());
        outputs
    }

    pub(super) fn handle_melee_attack(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let attack: Option<CombatTargetedMeleeAttack> = parse(action_data);
        let Some(attack) = attack else {
            self.log(&format!("UNPARSEABLE_ATTACK size={}", action_data.len()));
            return Vec::new();
        };
        let target = attack.object_id.0;
        self.attack(CombatMode::MELEE, target, attack.height, attack.power)
    }

    pub(super) fn handle_missile_attack(&mut self, action_data: &[u8]) -> Vec<Vec<u8>> {
        let attack: Option<CombatTargetedMissileAttack> = parse(action_data);
        let Some(attack) = attack else {
            self.log(&format!("UNPARSEABLE_SHOT size={}", action_data.len()));
            return Vec::new();
        };
        let target = attack.object_id.0;
        self.attack(CombatMode::MISSLE, target, attack.height, attack.accuracy)
    }

    fn attack(
        &mut self,
        mode: CombatMode,
        target: u32,
        height: AttackHeight,
        power: f32,
    ) -> Vec<Vec<u8>> {
        // As in ACE (`HandleActionTargetedMeleeAttack`, and the same for missiles)
        let is_busy = self.healing.is_some() || self.praying.is_some() || self.casting.is_some();
        if is_busy || self.is_dying() {
            let mut outputs = self.build_error(WeenieError::YoureTooBusy);
            outputs.extend(self.build_fight(Fight::Done(None)));
            return outputs;
        }
        let mut outputs = self.end_errand();
        let now = (self.now_fn)();
        if let Some(presence) = &self.presence {
            presence.attack(now, mode, target, height, power);
        }
        outputs.extend(self.drain_mailbox());
        outputs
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

    /// Set whether the player charges at what they attack.
    pub(super) fn charge(&self, on: bool) {
        if let Some(presence) = &self.presence {
            presence.charge(on);
        }
    }

    async fn repeat_attacks(&self, on: bool) {
        let presence = self.presence.as_ref();
        if presence.is_some_and(|presence| presence.attack_once(!on)) {
            self.save(|stats| stats.attacks_once = !on).await;
        }
    }

    /// Another connection plays the character now, so nobody tells this client anymore that
    /// its attack is over. It needs that, see `Session::leave_fight`.
    pub(super) fn end_lost_attack(&mut self) -> Vec<Vec<u8>> {
        if !self.is_attacking {
            return Vec::new();
        }
        self.build_fight(Fight::Done(Some(WeenieError::ActionCancelled)))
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
                    let mode = state.motion.stance.mode().bits() as i32;
                    outputs.extend(self.build_item_total(PropertyInt::CombatMode, mode));
                    outputs.extend(self.forget_errand());
                }
                outputs
            }
            Fight::Nocked(arrows) => self.build_nocked(arrows),
            Fight::Unnocked(arrows) => self.build_unnocked(arrows),
            Fight::HandEmptied(stack) => self.build_hand_emptied(stack),
            Fight::HandFilled(stack) => self.build_hand_filled(stack),
            Fight::OutOfArrows => self.build_status("You are out of ammunition!"),
            Fight::Approach {
                by,
                state,
                target,
                at,
                manner,
            } => self.build_approach(by, &state, target, &at, manner),
            Fight::Turn { by, state, target } => self.build_turn(by, &state, target),
            Fight::Faces { npc, state, target } => self.build_npc_turn(npc, &state, target),
            Fight::Words { by, name, text } => self.build_spell_words(by, &name, &text),
            Fight::Weaves { text, .. } => self.build_weaving(&text),
            Fight::EffectOnItem {
                item,
                script,
                speed,
            } => self.build_script(item, script, speed),
            Fight::SoundOfItem(item, sound) => self.build_sound_of(item, sound, 1.0),
            Fight::Effect { on, script, speed } => self.build_script(on, script, speed),
            Fight::Swing(strike) | Fight::MonsterSwing(strike) => self.build_swing(&strike),
            Fight::Casts { monster, state } => {
                // It turned to its target.
                let mut outputs = self.build_position(monster, &state);
                outputs.extend(self.build_monster_motion(monster, &state));
                outputs
            }
            Fight::Roused { monster, state } | Fight::Calmed { monster, state } => {
                self.build_monster_motion(monster, &state)
            }
            Fight::Gesture {
                monster,
                state,
                command,
            } => self.build_monster_gesture(monster, &state, command),
            Fight::Turned {
                monster,
                state,
                degrees,
            } => self.build_monster_turn(monster, &state, degrees),
            Fight::SetOut {
                monster,
                state,
                course,
            } => {
                let mut outputs = self.build_position(monster, &state);
                outputs.extend(self.build_course(monster, &state, course));
                outputs
            }
            Fight::OnItsWay { monster, state } => self.build_position(monster, &state),
            Fight::Began => {
                self.is_attacking = true;
                self.build_event(
                    GameEvent::CombatHandleCommenceAttackEvent,
                    &CombatHandleCommenceAttackEvent {},
                )
            }
            Fight::Hit {
                name,
                kind,
                damage,
                share,
                is_critical,
            } => self.build_event(
                GameEvent::CombatHandleAttackerNotificationEvent,
                &CombatHandleAttackerNotificationEvent {
                    defender_name: name,
                    type_: kind,
                    damage_percent: share,
                    damage,
                    critical: is_critical,
                    attack_conditions: AttackConditionsMask::empty(),
                },
            ),
            Fight::Health { target, share } => self.build_health(target, share),
            Fight::OwnVital(index, value) => self.build_own_vital(index, value),
            Fight::Exhausted => self.build_status("You're exhausted!"),
            Fight::Healed { healer, amount } => self.build_healed(&healer, amount),
            Fight::Sound { by, sound } => self.build_sound_of(by, sound, 1.0),
            Fight::Enchanted(enchantment) => self.build_enchantment(&enchantment),
            Fight::Dispelled(spells) => self.build_dispelled(&spells),
            Fight::Magic(text) => self.build_typed_textbox_string(&text, ChatFragmentType::Magic),
            Fight::Launched(flying) => self.build_launch(&flying),
            Fight::Burst(id, bolt, intensity) => self.build_burst(id, bolt, intensity),
            Fight::Landed(arrow) => self.build_sound_of(arrow, Sound::Collision, 1.0),
            Fight::Error(error) => self.build_error(error),
            // The message is the same for everything.
            Fight::BurntOut(bolt) => self.build_player_delete_object(bolt),
            Fight::Killed(message) => self.build_event(
                GameEvent::CombatHandleVictimNotificationEventOther,
                &CombatHandleVictimNotificationEventOther { message },
            ),
            Fight::Died { monster, state } => {
                // It may have been on its way.
                let mut outputs = self.build_position(monster, &state);
                outputs.extend(self.build_monster_motion(monster, &state));
                outputs
            }
            Fight::Missed(defender_name) => self.build_event(
                GameEvent::CombatHandleEvasionAttackerNotificationEvent,
                &CombatHandleEvasionAttackerNotificationEvent { defender_name },
            ),
            Fight::Hurt {
                attacker,
                kind,
                damage,
                share,
                is_critical,
                location,
                health,
            } => {
                // In the order of the retail captures.
                let mut outputs = self.build_own_vital(0, health);
                outputs.extend(self.build_event(
                    GameEvent::CombatHandleDefenderNotificationEvent,
                    &CombatHandleDefenderNotificationEvent {
                        attacker_name: attacker,
                        type_: kind,
                        damage_percent: share,
                        damage,
                        location,
                        critical: is_critical,
                        attack_conditions: AttackConditionsMask::empty(),
                    },
                ));
                outputs
            }
            Fight::LogsOff(log_off) => self.build_log_off(&log_off),
            Fight::Fell(Fall { message, state }) => {
                let mut outputs = match message {
                    LastWords::Killed(message) => self.build_event(
                        GameEvent::CombatHandleVictimNotificationEventSelf,
                        &CombatHandleVictimNotificationEventSelf { message },
                    ),
                    LastWords::Suicide => self.build_error(WeenieError::YouKilledYourself),
                    LastWords::Tick(text) => {
                        self.build_typed_textbox_string(&text, ChatFragmentType::Magic)
                    }
                };
                outputs.extend(self.build_own_motion(&state, &state.motion));
                outputs.extend(self.end_actions());
                outputs
            }
            Fight::Weakened(toll) => self.build_weakened(toll),
            Fight::PlayerDied {
                message,
                killed,
                killer,
            } => {
                let payload = encode_message(&CombatHandlePlayerDeathEvent {
                    message,
                    killed_id: ObjectId(killed),
                    killer_id: ObjectId(killer),
                });
                self.build_s2c_message_in_group(
                    S2CMessage::CombatHandlePlayerDeathEvent as u32,
                    &payload,
                    GameMessageGroup::UIQueue,
                )
            }
            Fight::Shielded(player) => {
                let mut outputs = Vec::new();
                if player == self.actor_identity().0 {
                    outputs = self.build_error(WeenieError::LifestoneMagicProtectsYou);
                }
                outputs.extend(self.build_script(player, SHIELD, 1.0));
                outputs
            }
            Fight::Unprotected { by_acting } => {
                // Both are in the captures.
                let text = if by_acting {
                    "Your actions have dispelled the Lifestone's magic!"
                } else {
                    "You're no longer protected by the Lifestone's magic!"
                };
                self.build_typed_textbox_string(text, ChatFragmentType::Magic)
            }
            Fight::Refused { error, name } => self.build_error_about(error, &name),
            Fight::Defeat(text) => {
                self.build_typed_textbox_string(&text, ChatFragmentType::Default)
            }
            Fight::Became {
                status,
                number,
                reason,
            } => {
                let mut outputs = self.build_error(reason);
                let (id, _) = self.actor_identity();
                outputs.extend(self.build_killer_status(id, status, number));
                outputs
            }
            Fight::Evaded(attacker_name) => self.build_event(
                GameEvent::CombatHandleEvasionDefenderNotificationEvent,
                &CombatHandleEvasionDefenderNotificationEvent { attacker_name },
            ),
            Fight::Done(reason) => {
                self.is_attacking = false;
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
                sound,
                blood,
                wound,
            } => {
                // In the order of the retail captures
                let mut outputs = self.build_sound_of(target, sound, HIT_VOLUME);
                if let Some((kind, volume)) = wound {
                    outputs.extend(self.build_sound_of(target, wound_sound(&kind), volume));
                }
                let (script, speed) = match blood {
                    Some(speed) => (splatter(&height, side), speed),
                    None => (spark(&height, side), SPARK_SPEED),
                };
                outputs.extend(self.build_script(target, script, speed));
                outputs
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use asheron_rs::enums::{AttackHeight, CurVitalId};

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
        assert_eq!(
            GameEvent::CombatHandleDefenderNotificationEvent as u32,
            0x1B2
        );
        assert_eq!(
            GameEvent::CombatHandleEvasionDefenderNotificationEvent as u32,
            0x1B4
        );
        assert_eq!(
            S2CMessage::QualitiesPrivateUpdateAttribute2ndLevel as u32,
            0x2E9
        );
        assert_eq!(CurVitalId::CurrentHealth as u32, 2);
        assert_eq!(GameEvent::CombatHandleAttackDoneEvent as u32, 0x1A7);
        assert_eq!(GameEvent::CombatHandleCommenceAttackEvent as u32, 0x1B8);
        assert_eq!(Sound::HitFlesh1 as u32, 0x30);
        assert_eq!(wound_sound(&DamageType::BLUDGEONING) as u32, 0xD);
        assert_eq!(wound_sound(&DamageType::PIERCING) as u32, 0xE);
        for element in [
            DamageType::COLD,
            DamageType::FIRE,
            DamageType::ACID,
            DamageType::ELECTRIC,
        ] {
            assert_eq!(wound_sound(&element) as u32, 0xC);
        }
        assert_eq!(PropertyInt::CombatMode as u32, 40);
        assert_eq!(DamageType::BLUDGEONING.bits(), 4);
    }

    #[test]
    fn blood_flies_from_where_the_hit_was() {
        // In a capture, a low hit from behind and the left had 0x5B.
        assert_eq!(splatter(&AttackHeight::Low, [false, false]), 0x5B);
        assert_eq!(splatter(&AttackHeight::Medium, [true, false]), 0x61);
        assert_eq!(splatter(&AttackHeight::High, [true, true]), 0x66);
        assert_eq!(spark(&AttackHeight::Low, [false, false]), 0x67);
        assert_eq!(spark(&AttackHeight::High, [true, true]), 0x72);
    }
}
