use asheron_rs::enums::{Gender, HeritageGroup};

use gromnie_client::client::ace_protocol::{AceCharGenConfig, AceCharGenResult};

/// Builder for creating ACE-compatible characters with sensible defaults
pub struct CharacterBuilder {
    config: AceCharGenConfig,
}

impl CharacterBuilder {
    /// Create a new character builder with default values
    pub fn new(name: String) -> Self {
        Self {
            config: AceCharGenConfig::new(name),
        }
    }

    /// Create a character with a timestamped name for testing
    pub fn new_test_character() -> Self {
        let char_name = format!("TestChar{}", chrono::Utc::now().timestamp() % 10000);
        Self::new(char_name)
    }

    /// Set the character's heritage
    pub fn heritage(mut self, heritage: HeritageGroup) -> Self {
        self.config.heritage = heritage;
        self
    }

    /// Set the character's gender
    pub fn gender(mut self, gender: Gender) -> Self {
        self.config.gender = gender;
        self
    }

    /// Set character attributes (strength, endurance, coordination, quickness, focus, self)
    pub fn attributes(
        mut self,
        strength: u32,
        endurance: u32,
        coordination: u32,
        quickness: u32,
        focus: u32,
        self_: u32,
    ) -> Self {
        self.config.strength = strength;
        self.config.endurance = endurance;
        self.config.coordination = coordination;
        self.config.quickness = quickness;
        self.config.focus = focus;
        self.config.self_ = self_;
        self
    }

    /// Build the character generation result
    pub fn build(self) -> AceCharGenResult {
        AceCharGenResult::from_generic(self.config)
    }
}
