//! Using a gem that changes a skill or attributes, or gives an augmentation. The player is asked
//! first.
//!
//! All of this is what retail servers sent in January 2017 for the 112 questions about skills
//! and attributes and the 57 about augmentations in the captures, unless a comment says otherwise. The rules are in `crate::alterations`.

use std::time::Duration;

use asheron_rs::enums::{
    ConfirmationType, GameEvent, PropertyInt64, WeenieError, WeenieErrorWithString,
};
use asheron_rs::gameactions::CharacterConfirmationResponse;
use asheron_rs::gameevents::{CharacterConfirmationDone, CharacterConfirmationRequest};

use super::Connection;
use super::contracts::UsedUp;
use super::examine::int;
use super::items::parse;
use super::waking::time_left;
use crate::alterations::{Alteration, Refusal, is_specialized};
use crate::augmentations::Augmentation;
use crate::experience::CharacterStats;
use crate::items::is_item_id;
use crate::protocol;
use crate::world::{News, Presence};

/// How long someone has to answer, in seconds. After that, it's a no.
///
/// Nobody in the captures let such a question run out, so retail's limit isn't known, only that it
/// was longer than 13.55 seconds, which one player took. This is ACE's (`confirmationTimeout` in
/// `ConfirmationManager.cs`), as the maintainer decided on 2026-12-31.
const ANSWER_SECONDS: f64 = 30.0;

/// ACE's `PlayScript.AugmentationUseOther`, for both augmentations that there are. asheron-rs has no
/// names for these.
const AUGMENTED: i32 = 0x9F;

/// A question that the player has to answer.
#[derive(Debug)]
pub(super) struct Altering {
    /// The ID of the gem.
    gem: u32,
    kind: ConfirmationType,
    number: u32,
    question: String,
    ends_at: f64,
}

impl Altering {
    /// How long the player still has to answer.
    pub(super) fn time_left(&self, now: f64) -> Duration {
        time_left(self.ends_at, now, ANSWER_SECONDS)
    }

    /// What the client is told if it doesn't work and there's no better reason. No capture has
    /// that.
    fn failure(&self) -> WeenieError {
        match self.kind {
            ConfirmationType::AlterAttribute => WeenieError::YouHaveFailedToAlterAttributes,
            ConfirmationType::Augmentation => WeenieError::YouFailedToCompleteAugmentation,
            _ => WeenieError::YouFailToAlterSkill,
        }
    }
}

/// The answer to one of these. `None` if it's something else.
pub(super) fn parse_answer(opcode: u32, data: &[u8]) -> Option<CharacterConfirmationResponse> {
    if opcode != protocol::GAME_ACTION_CONFIRMATION_RESPONSE {
        return None;
    }
    let answer: CharacterConfirmationResponse = parse(data)?;
    let kinds = [
        ConfirmationType::AlterSkill,
        ConfirmationType::AlterAttribute,
        ConfirmationType::Augmentation,
    ];
    kinds.contains(&answer.type_).then_some(answer)
}

impl Connection {
    /// Use a gem that changes the character. Returns `None` if it isn't one that they have.
    pub(super) async fn use_altering_gem(
        &mut self,
        id: u32,
    ) -> Result<Option<Vec<Vec<u8>>>, WeenieError> {
        // NPCs and players can't be in anyone's inventory.
        if !is_item_id(id) {
            return Ok(None);
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await;
        let inventory = inventory.ok_or(WeenieError::ActionCancelled)?;
        let Ok(item) = inventory.carried(id) else {
            return Ok(None);
        };
        let Some(alteration) = item.stack.definition.alteration() else {
            return Ok(None);
        };
        // As in ACE (`CheckUseRequirements` in `WorldObject_Use.cs`)
        if let Some(outputs) = self.refuse_olthoi() {
            return Ok(Some(outputs));
        }
        if self.is_traded(id) {
            return Err(WeenieError::TradeItemBeingTraded);
        }
        if self.is_busy() {
            return Err(WeenieError::YoureTooBusy);
        }
        let stats = self.load_stats(character_id).await?;
        let heritage = self.flow.character_setup.heritage_group;
        if let Err(refusal) = alteration.apply(&mut stats.clone(), heritage) {
            return Ok(Some(self.build_alteration_refusal(refusal)));
        }
        Ok(Some(self.ask_to_alter(id, alteration, &stats)))
    }

    /// The client waits until it's told that using the gem is done, which is after the answer.
    fn ask_to_alter(
        &mut self,
        gem: u32,
        alteration: Alteration<'_>,
        stats: &CharacterStats,
    ) -> Vec<Vec<u8>> {
        self.last_question = self.last_question.wrapping_add(1);
        let altering = Altering {
            gem,
            kind: match alteration {
                Alteration::Move { .. } => ConfirmationType::AlterAttribute,
                Alteration::Specialize(_) | Alteration::Lower(_) => ConfirmationType::AlterSkill,
                Alteration::Augment { .. } => ConfirmationType::Augmentation,
            },
            number: self.last_question,
            question: alteration.question(stats),
            ends_at: (self.now_fn)() + ANSWER_SECONDS,
        };
        let request = CharacterConfirmationRequest {
            confirmation_type: altering.kind.clone(),
            context_id: altering.number,
            text: altering.question.clone(),
        };
        self.altering = Some(altering);
        self.build_event(GameEvent::CharacterConfirmationRequest, &request)
    }

    /// This counts once, only for the last question, and only until that closes.
    pub(super) async fn handle_alteration_answer(
        &mut self,
        answer: &CharacterConfirmationResponse,
    ) -> Vec<Vec<u8>> {
        let mut outputs = self.hear_of_death();
        let is_asked = |it: &mut Altering| (it.number, &it.kind) == (answer.context, &answer.type_);
        let Some(altering) = self.altering.take_if(is_asked) else {
            // The client says no by itself when it hears that a question closes.
            if answer.accepted {
                self.log(&format!("UNEXPECTED_ALTERATION {}", answer.context));
            }
            return outputs;
        };
        // The host may be late.
        if altering.time_left((self.now_fn)()).is_zero() {
            outputs.extend(self.close_alteration(&altering));
        } else if answer.accepted {
            let altered = self.alter(&altering).await;
            outputs.extend(altered.unwrap_or_else(|| self.build_use_done(altering.failure())));
        } else {
            outputs.extend(self.build_use_done(WeenieError::None));
        }
        outputs
    }

    /// Nobody answered in time. It's as for crafting, and then as after a no.
    pub(super) fn close_alteration(&mut self, altering: &Altering) -> Vec<Vec<u8>> {
        let mut outputs = self.build_textbox_string("You waited too long to answer the question!");
        let done = CharacterConfirmationDone {
            confirmation_type: altering.kind.clone(),
            context_id: altering.number,
        };
        outputs.extend(self.build_event(GameEvent::CharacterConfirmationDone, &done));
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs
    }

    /// The player said yes. A lot can have happened since the question, so all of it is checked
    /// again. The gem is used up in the same moment as the change is stored. `None` if something
    /// fails, and then nothing changed.
    async fn alter(&mut self, altering: &Altering) -> Option<Vec<Vec<u8>>> {
        let id = altering.gem;
        if self.is_traded(id) {
            return Some(self.build_use_done(WeenieError::TradeItemBeingTraded));
        }
        let locks = self.lock_items(None).await?;
        // A death has to be stored first, as that changes the stats too.
        let presence = self.presence.as_ref();
        if presence.is_none_or(Presence::has_unstored_death) {
            return None;
        }
        let (character_id, _) = self.actor_identity();
        let inventory = self.load_items(character_id).await?;
        let alteration = inventory.carried(id).ok()?.stack.definition.alteration()?;
        let old = self.stored_stats().await?;
        let mut before = old.clone();
        // Some requirements count spells.
        self.add_worn_spells(character_id, &mut before);
        if alteration.question(&before) != altering.question {
            self.log(&format!("OUTDATED_ALTERATION by {character_id}"));
            return None;
        }
        let mut stats = before.clone();
        let heritage = self.flow.character_setup.heritage_group;
        if let Err(refusal) = alteration.apply(&mut stats, heritage) {
            return Some(self.build_alteration_refusal(refusal));
        }
        let mut worn = inventory.items().iter().filter(|it| it.worn_in().is_some());
        if worn.any(|it| it.stack.definition.is_lost_by(&before, &stats)) {
            return Some(self.build_worn_refusal(alteration, &before));
        }
        stats.enchantments.set_worn(Vec::new());
        let used = self.use_up(&locks, id, &inventory, [&old, &stats], None);
        let used = used.await?;
        if let Some(presence) = &self.presence {
            presence.set_stats((self.now_fn)(), &stats);
        }
        self.log(&format!("ALTERED {character_id}: {}", altering.question));
        Some(self.build_altered(alteration, [&before, &stats], used))
    }

    /// The order is that of all 108 captured changes of skills and attributes.
    fn build_altered(
        &mut self,
        alteration: Alteration<'_>,
        [before, stats]: [&CharacterStats; 2],
        mut used: UsedUp,
    ) -> Vec<Vec<u8>> {
        let mut outputs = std::mem::take(&mut used.outputs);
        let heritage = self.flow.character_setup.heritage_group;
        let credits = stats.available_skill_credits(heritage);
        let (text, reason) = match alteration {
            Alteration::Specialize(skill) => {
                outputs.extend(self.build_private_update_credits(credits));
                outputs.extend(self.build_private_update_skill(stats, skill));
                let done = WeenieErrorWithString::YouHaveSucceededSpecializingSkill;
                (Some((done, skill.name)), WeenieError::None)
            }
            Alteration::Lower(skill) => {
                outputs.extend(self.build_private_update_skill(stats, skill));
                // Not if the skill had none.
                if stats.available_experience != before.available_experience {
                    outputs.extend(self.build_private_update_int64(
                        PropertyInt64::AvailableExperience,
                        stats.available_experience as i64,
                    ));
                }
                outputs.extend(self.build_private_update_credits(credits));
                let done = match is_specialized(before, skill) {
                    true => WeenieErrorWithString::YouHaveSucceededUnspecializingSkill,
                    false => WeenieErrorWithString::YouHaveSucceededUntrainingSkill,
                };
                (Some((done, skill.name)), WeenieError::None)
            }
            Alteration::Move { from, to } => {
                outputs.extend(self.build_attributes(stats, [from, to]));
                // The client has a text for this. ACE sends an event of its own for that.
                (None, WeenieError::YouHaveSucceededTransferringAttributes)
            }
            Alteration::Augment {
                augmentation, name, ..
            } => {
                outputs.extend(self.build_augmented(augmentation, name, stats, &used));
                return outputs;
            }
        };
        outputs.extend(self.build_new_burden(&used));
        if let Some((done, name)) = text {
            outputs.extend(self.build_error_about(done, name));
        }
        outputs.extend(self.build_use_done(reason));
        outputs.extend(self.build_used_up(&used.items));
        outputs
    }

    /// Everyone near sees it too. The order is that of 56 of the 57 captured ones. ACE also says how
    /// much the character can carry now, which retail never did.
    fn build_augmented(
        &mut self,
        augmentation: Augmentation,
        name: &str,
        stats: &CharacterStats,
        used: &UsedUp,
    ) -> Vec<Vec<u8>> {
        let (character_id, own_name) = self.actor_identity();
        let count = int(stats.augmentations.count(augmentation));
        let mut outputs = self.build_item_total(augmentation.property(), count);
        outputs.extend(self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        ));
        let done = WeenieErrorWithString::YouSuccededAcquiringAugmentation;
        outputs.extend(self.build_error_about(done, name));
        outputs.extend(self.build_use_done(WeenieError::None));
        outputs.extend(self.build_new_burden(used));
        outputs.extend(self.build_script(character_id, AUGMENTED, 1.0));
        let text = format!("{own_name} has acquired the {name} augmentation!");
        outputs.extend(self.build_textbox_string(&text));
        outputs.extend(self.build_used_up(&used.items));
        if let Some(presence) = &self.presence {
            presence.show_effect(AUGMENTED, 1.0);
            presence.tell_near(&News::Augmented(text));
        }
        outputs
    }

    fn build_attributes(&mut self, stats: &CharacterStats, indexes: [usize; 2]) -> Vec<Vec<u8>> {
        let updates = indexes
            .map(|index| self.build_private_update_attribute(index, &stats.attributes[index]));
        updates.concat()
    }

    fn build_alteration_refusal(&mut self, refusal: Refusal) -> Vec<Vec<u8>> {
        match refusal {
            Refusal::About(error, what) => {
                let mut outputs = self.build_error_about(error, &what);
                outputs.extend(self.build_use_done(WeenieError::None));
                outputs
            }
            Refusal::Because(error) => self.build_cast_error(error),
            Refusal::Impossible => self.build_use_done(WeenieError::YouFailToAlterSkill),
        }
    }

    /// The character couldn't put on something anymore that they wear.
    ///
    /// The captures only show it for attributes, twice, where the client got both as they were. That
    /// it's the same for skills is our reading. ACE refuses if anything worn needs the skill at all,
    /// already before the question: see `docs/server/ace-differences.md`.
    fn build_worn_refusal(
        &mut self,
        alteration: Alteration<'_>,
        stats: &CharacterStats,
    ) -> Vec<Vec<u8>> {
        match alteration {
            Alteration::Move { from, to } => {
                let mut outputs = self.build_attributes(stats, [from, to]);
                let reason = WeenieError::CannotTransferAttributesWhileWieldingItem;
                outputs.extend(self.build_use_done(reason));
                outputs
            }
            Alteration::Specialize(skill) | Alteration::Lower(skill) => {
                let error = WeenieErrorWithString::CannotLowerSkillWhileWieldingItem;
                self.build_alteration_refusal(Refusal::About(error, skill.name.into()))
            }
            // No requirement has to do with these.
            Alteration::Augment { .. } => {
                self.build_use_done(WeenieError::YouFailedToCompleteAugmentation)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_told_apart_by_their_kind() {
        let opcode = protocol::GAME_ACTION_CONFIRMATION_RESPONSE;
        for (kind, is_one) in [
            (1, false),
            (2, true),
            (3, true),
            (5, false),
            (6, true),
            (7, false),
        ] {
            let data: Vec<u8> = [kind, 26_u32, 1].map(u32::to_le_bytes).concat();
            let answer = parse_answer(opcode, &data);
            assert_eq!(answer.is_some(), is_one, "{kind}");
            assert!(answer.is_none_or(|it| (it.context, it.accepted) == (26, true)));
            assert!(parse_answer(opcode + 1, &data).is_none());
        }
        assert!(parse_answer(opcode, &[]).is_none());
    }

    #[test]
    fn values_have_the_numbers_of_the_captures() {
        assert_eq!(ConfirmationType::AlterSkill as u32, 2);
        assert_eq!(ConfirmationType::AlterAttribute as u32, 3);
        assert_eq!(ConfirmationType::Augmentation as u32, 6);
        let cannot = WeenieError::CannotTransferAttributesWhileWieldingItem;
        assert_eq!(cannot as u32, 0x4E0);
        let done = WeenieError::YouHaveSucceededTransferringAttributes;
        assert_eq!(done as u32, 0x4E1);
        // No capture has these three, whose numbers are also ACE's.
        assert_eq!(WeenieError::YouFailToAlterSkill as u32, 0x4D0);
        assert_eq!(WeenieError::YouHaveFailedToAlterAttributes as u32, 0x4DD);
        assert_eq!(WeenieError::YouFailedToCompleteAugmentation as u32, 0x556);
    }
}
