//! Skill training: what clients can ask for, and what they're told.

use super::Connection;
use super::world_entry::{push_u16, write_u32s};
use crate::experience::CharacterStats;
use crate::protocol::{
    self, GAME_ACTION_TRAIN_SKILL, OPCODE_QUALITIES_PRIVATE_UPDATE_INT,
    OPCODE_QUALITIES_PRIVATE_UPDATE_SKILL,
};
use crate::skills::{self, CREATION_SKILLS, SKILLS, SkillInfo, UNTRAINED_CLASS};
use asheron_rs::enums::{ChatFragmentType, GameMessageGroup, PropertyInt, PropertyInt64};

/// How many training actions a client can send at once.
const BURST: f64 = 20.0;
/// How many more it can send each second after that.
const ACTIONS_PER_SECOND: f64 = 5.0;

/// What a connection remembers about training skills.
pub(crate) struct SkillUpdates {
    /// The number of the last update of each skill.
    skills: [u8; CREATION_SKILLS],
    /// The number of the last update of the credits.
    credits: u8,
    limit: Limit,
}

impl Default for SkillUpdates {
    fn default() -> Self {
        Self {
            skills: [0; CREATION_SKILLS],
            credits: 0,
            limit: Limit {
                actions: BURST,
                updated: None,
            },
        }
    }
}

/// Keeps a client from having the store read and written all the time.
struct Limit {
    /// How many actions the client can send now.
    actions: f64,
    /// The time in seconds when `actions` was right.
    updated: Option<f64>,
}

impl Limit {
    /// Whether another action is fine.
    fn allows(&mut self, now: f64) -> bool {
        // Hosts' clocks can be set back. Count from there on: when it's set
        // forward again, that allows another burst, but waiting until it's
        // caught up could stop the player from training for hours.
        let passed = (now - self.updated.unwrap_or(now)).max(0.0);
        self.updated = Some(now);
        self.actions = (self.actions + passed * ACTIONS_PER_SECOND).min(BURST);
        if self.actions < 1.0 {
            return false;
        }
        self.actions -= 1.0;
        true
    }
}

/// Write a skill as it is on the wire, after its number.
fn write_skill(out: &mut Vec<u8>, stats: &CharacterStats, id: u32) {
    let stat = stats.skills.get(id);
    push_u16(out, stat.map_or(0, |stat| stat.ranks()));
    // According to ACE, the client otherwise takes the innate points for
    // experience.
    push_u16(out, 1);
    let class = stat.map_or(UNTRAINED_CLASS, |stat| stat.class());
    let experience = stat.map_or(0, |stat| stat.experience_spent);
    let innate = stat.map_or(0, |stat| stat.innate_points());
    // The last one is how hard the last use was.
    write_u32s(out, &[class, experience, innate, 0]);
    out.extend_from_slice(&0f64.to_le_bytes()); // When it was last used
}

/// The hash table with every skill in Login_PlayerDescription.
pub(super) fn write_skill_table(out: &mut Vec<u8>, stats: &CharacterStats) {
    // Hash tables go out bucket by bucket, like ACE's.
    const BUCKETS: u32 = 32;
    let mut ids = SKILLS.map(|skill| skill.id);
    ids.sort_by_key(|id| (id % BUCKETS, *id));
    push_u16(out, ids.len() as u16);
    push_u16(out, BUCKETS as u16);
    for id in ids {
        write_u32s(out, &[id]);
        write_skill(out, stats, id);
    }
}

impl Connection {
    /// Train a skill with credits, or put experience into it. Returns what
    /// the client is told.
    pub(super) async fn handle_train_skill(
        &mut self,
        opcode: u32,
        action_data: &[u8],
    ) -> Vec<Vec<u8>> {
        let (character, name) = self.actor_identity();
        let Some((id, amount)) = protocol::parse_train_skill(action_data) else {
            self.log(&format!(
                "UNPARSEABLE_TRAIN_SKILL opcode=0x{opcode:04x} size={}",
                action_data.len()
            ));
            return Vec::new();
        };
        // Only for whoever plays the character now
        if !self.presence.as_ref().is_some_and(|p| p.is_current()) {
            self.log(&format!("TRAIN_SKILL_IGNORED {name} ({character}) is gone"));
            return Vec::new();
        }
        let now = (self.now_fn)();
        if !self.flow.skill_updates.limit.allows(now) {
            self.log(&format!("TRAIN_SKILL_LIMITED {name} ({character})"));
            return self.build_textbox_string("You're training too fast. Wait a moment.");
        }
        let Some(skill) = skills::info(id) else {
            self.log(&format!("INVALID_TRAIN_SKILL id=0x{id:04x} (not a skill)"));
            return Vec::new();
        };
        if opcode == GAME_ACTION_TRAIN_SKILL {
            self.raise_skill(character, skill, amount).await
        } else {
            self.train_skill(character, skill, amount).await
        }
    }

    async fn train_skill(
        &mut self,
        character: u32,
        skill: &'static SkillInfo,
        offered: u32,
    ) -> Vec<Vec<u8>> {
        let heritage = self.flow.character_setup.heritage_group;
        let trained = self
            .update_stats(character, |stats| {
                stats.train_skill(skill, offered, heritage)
            })
            .await;
        let Some((stats, result)) = trained else {
            return self.build_training_failure();
        };
        self.log(&format!(
            "TRAIN_SKILL {} character={character} offered={offered}: {result:?}",
            skill.name
        ));
        let credits = stats.available_skill_credits(heritage);
        let what = match result {
            Ok(()) => format!("{} trained.", skill.name),
            Err(_) => format!("Failed to train {}!", skill.name),
        };
        // If this failed, the client is wrong about something. This also tells
        // it what's right.
        let mut outputs = self.build_private_update_skill(&stats, skill);
        outputs.extend(self.build_private_update_credits(credits));
        outputs.extend(self.build_typed_textbox_string(
            &format!("{what} You now have {credits} credits available."),
            ChatFragmentType::Advancement,
        ));
        outputs
    }

    async fn raise_skill(
        &mut self,
        character: u32,
        skill: &'static SkillInfo,
        amount: u32,
    ) -> Vec<Vec<u8>> {
        let raised = self
            .update_stats(character, |stats| stats.raise_skill(skill, amount))
            .await;
        let Some((stats, result)) = raised else {
            return self.build_training_failure();
        };
        self.log(&format!(
            "RAISE_SKILL {} character={character} amount={amount} available={}: {result:?}",
            skill.name, stats.available_experience
        ));
        // As above, this also puts a client right that's wrong.
        let mut outputs = self.build_private_update_int64(
            PropertyInt64::AvailableExperience,
            stats.available_experience as i64,
        );
        outputs.extend(self.build_private_update_skill(&stats, skill));
        let level = stats.skill_level(skill);
        if let (Ok(1..), Some(level)) = (result, level) {
            let stat = stats.skills.get(skill.id);
            let end = if stat.is_some_and(|stat| stat.is_at_maximum()) {
                " and has reached its upper limit"
            } else {
                ""
            };
            outputs.extend(self.build_typed_textbox_string(
                &format!("Your base {} skill is now {level}{end}!", skill.name),
                ChatFragmentType::Advancement,
            ));
        }
        outputs
    }

    fn build_training_failure(&mut self) -> Vec<Vec<u8>> {
        self.build_textbox_string("Your training couldn't be saved. Try again.")
    }

    /// asheron-rs can't write this for Shield, which its `SkillId` doesn't
    /// have.
    fn build_private_update_skill(
        &mut self,
        stats: &CharacterStats,
        skill: &SkillInfo,
    ) -> Vec<Vec<u8>> {
        let mut payload = Vec::new();
        let sequences = &mut self.flow.skill_updates.skills;
        payload.push(next_sequence(sequences.get_mut(skill.id as usize)));
        write_u32s(&mut payload, &[skill.id]);
        write_skill(&mut payload, stats, skill.id);
        self.build_s2c_message_in_group(
            OPCODE_QUALITIES_PRIVATE_UPDATE_SKILL,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }

    fn build_private_update_credits(&mut self, credits: u32) -> Vec<Vec<u8>> {
        let sequence = Some(&mut self.flow.skill_updates.credits);
        let mut payload = vec![next_sequence(sequence)];
        let property = PropertyInt::AvailableSkillCredits as u32;
        write_u32s(&mut payload, &[property, credits]);
        self.build_s2c_message_in_group(
            OPCODE_QUALITIES_PRIVATE_UPDATE_INT,
            &payload,
            GameMessageGroup::UIQueue,
        )
    }
}

fn next_sequence(sequence: Option<&mut u8>) -> u8 {
    sequence.map_or(0, |sequence| {
        *sequence = sequence.wrapping_add(1);
        *sequence
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_allows_a_burst_and_recovers() {
        let mut limit = SkillUpdates::default().limit;
        let mut allowed = |now| (0..100).filter(|_| limit.allows(now)).count();
        assert_eq!(allowed(1000.0), 20);
        assert_eq!(allowed(1001.0), 5);
        // A clock that's set back or broken doesn't help.
        assert_eq!(allowed(0.0), 0);
        assert_eq!(allowed(f64::NAN), 0);
        assert_eq!(allowed(1.0), 0);
        assert_eq!(allowed(1e9), 20);
    }

    #[test]
    fn every_skill_has_an_update_number() {
        assert!(SKILLS.iter().all(|s| (s.id as usize) < CREATION_SKILLS));
    }
}
