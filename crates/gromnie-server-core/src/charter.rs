//! What an allegiance decided about itself, and who may decide.
//!
//! An allegiance's charter belongs to its monarch. Someone who swears to a
//! patron loses theirs. This is only the rules: `crate::world` stores the
//! charters, and tells the players.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::name::has_valid_characters;
use crate::protocol::is_encodable;

/// The levels of officers, as numbers. Each can do what those below can.
pub(crate) const SPEAKER: u32 = 1;
pub(crate) const SENESCHAL: u32 = 2;
pub(crate) const CASTELLAN: u32 = 3;
/// What a monarch counts as.
pub(crate) const MONARCH: u32 = 4;

/// How long a gag lasts, in seconds, as in retail.
pub(crate) const GAG_TIME: f64 = 300.0;

const MAX_OFFICERS: usize = 12;
const MAX_BANS: usize = 50;
const MAX_NAME_LENGTH: usize = 40;
const MAX_TITLE_LENGTH: usize = 20;
const MAX_MOTD_LENGTH: usize = 1000;
/// How long a name can't be changed again, in seconds.
const NAME_COOLDOWN: f64 = 24.0 * 60.0 * 60.0;

pub(crate) const NO_AUTHORITY: &str = "You don't have the authority to do that.";
const NO_LEVEL: &str = "That isn't a level. Officers have level 1, 2 or 3.";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Charter {
    /// Empty if there's none. The same goes for all other texts here.
    pub(crate) name: String,
    /// When it last got a name, in seconds.
    pub(crate) named_at: f64,
    /// The message of the day, and who wrote it.
    motd: String,
    motd_by: String,
    /// The levels of the officers, by character.
    pub(crate) officers: BTreeMap<u32, u32>,
    /// What officers are called, from the lowest level up.
    titles: [String; 3],
    /// Whether only approved players can join.
    pub(crate) locked: bool,
    /// The only one who can join in spite of the lock.
    pub(crate) approved: Option<Approved>,
    bans: Vec<Ban>,
    /// Who can't use allegiance chat, and until when.
    gags: BTreeMap<u32, f64>,
    /// Who can't use it until they ask to rejoin.
    pub(crate) chat_boots: BTreeSet<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Approved {
    pub(crate) id: u32,
    pub(crate) name: String,
}

/// Keeps out all characters of an account. Members only ever see the name of
/// the one that was banned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Ban {
    account: String,
    name: String,
}

impl Charter {
    /// For one in the store that can't be read. It keeps everyone out until the
    /// monarch looks after it.
    pub fn unreadable() -> Self {
        Self {
            locked: true,
            ..Self::default()
        }
    }

    /// The allegiance's name, or empty. No two allegiances have the same one, in
    /// any case.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Give the allegiance a name. This doesn't check whether another one has it.
    pub(crate) fn set_name(&mut self, now: f64, name: &str) -> Result<String, String> {
        let name = name.trim();
        if !has_valid_characters(name, MAX_NAME_LENGTH) {
            return Err(format!(
                "Allegiance names have up to {MAX_NAME_LENGTH} letters, spaces, - and '."
            ));
        }
        if name == self.name {
            return Err("That's the name already.".into());
        }
        if self.named_at > 0.0 && now < self.named_at + NAME_COOLDOWN {
            return Err("You can only do that once per day.".into());
        }
        self.name = name.into();
        self.named_at = now;
        Ok(format!("Your allegiance is called {name} now."))
    }

    pub(crate) fn describe_name(&self) -> String {
        match &*self.name {
            "" => "Your allegiance has no name.".into(),
            name => format!("Your allegiance is called {name}."),
        }
    }

    pub(crate) fn motd(&self) -> Option<String> {
        let motd = format!("\"{}\" -- {}", self.motd, self.motd_by);
        (!self.motd.is_empty()).then_some(motd)
    }

    pub(crate) fn set_motd(&mut self, text: &str, author: &str) -> Result<String, String> {
        let text = text.trim();
        if text.chars().count() > MAX_MOTD_LENGTH {
            return Err("That message is too long.".into());
        }
        // Another line could look like it's from the server.
        if text.is_empty() || text.chars().any(char::is_control) || !is_encodable(text) {
            return Err("That message can't be shown.".into());
        }
        self.motd = text.into();
        self.motd_by = author.into();
        Ok("Your message of the day has been set.".into())
    }

    pub(crate) fn clear_motd(&mut self) -> String {
        self.motd.clear();
        self.motd_by.clear();
        "Your allegiance has no message of the day anymore.".into()
    }

    /// What officers of this level are called.
    pub(crate) fn title(&self, level: u32) -> &str {
        let index = level.saturating_sub(SPEAKER) as usize;
        match self.titles.get(index).map(String::as_str) {
            None => "Monarch",
            Some("") => ["Speaker", "Seneschal", "Castellan"][index],
            Some(title) => title,
        }
    }

    pub(crate) fn set_title(&mut self, level: u32, title: &str) -> Result<String, String> {
        let index = level.checked_sub(SPEAKER).map(|index| index as usize);
        let own = index.and_then(|index| self.titles.get_mut(index));
        let own = own.ok_or(NO_LEVEL)?;
        let title = title.trim();
        if !has_valid_characters(title, MAX_TITLE_LENGTH) {
            return Err(format!(
                "Officer titles have up to {MAX_TITLE_LENGTH} letters, spaces, - and '."
            ));
        }
        *own = title.into();
        Ok(format!("Officers of level {level} are called {title} now."))
    }

    pub(crate) fn clear_titles(&mut self) -> String {
        self.titles = Default::default();
        "All officer titles are the usual ones again.".into()
    }

    pub(crate) fn describe_titles(&self) -> String {
        let titles = [SPEAKER, SENESCHAL, CASTELLAN].map(|level| self.title(level));
        let [first, second, third] = titles;
        format!("Allegiance officer titles:\n1. {first}\n2. {second}\n3. {third}")
    }

    /// Give a member this level. `by` is the level of who does it.
    pub(crate) fn set_officer(&mut self, by: u32, id: u32, level: u32) -> Result<(), String> {
        if !(SPEAKER..=CASTELLAN).contains(&level) {
            return Err(NO_LEVEL.into());
        }
        if by < CASTELLAN && level > SPEAKER {
            return Err(NO_AUTHORITY.into());
        }
        if self.officers.get(&id) == Some(&level) {
            return Err("That player has this level already.".into());
        }
        if self.officers.len() >= MAX_OFFICERS && !self.officers.contains_key(&id) {
            return Err("Your allegiance can't have any more officers.".into());
        }
        self.officers.insert(id, level);
        Ok(())
    }

    pub(crate) fn describe_lock(&self) -> String {
        let locked = if self.locked { "is" } else { "isn't" };
        format!("Your allegiance {locked} locked.")
    }

    pub(crate) fn describe_approved(&self) -> String {
        let name = self.approved.as_ref().map_or("Nobody", |a| &a.name);
        format!("{name} is approved to join your allegiance.")
    }

    /// This character doesn't exist anymore.
    pub(crate) fn forget(&mut self, id: u32) {
        self.approved.take_if(|approved| approved.id == id);
    }

    pub(crate) fn is_banned(&self, account: &str) -> bool {
        self.bans.iter().any(|ban| ban.account == account)
    }

    /// Whether it keeps anyone out, even if the monarch has no members now.
    pub(crate) fn restricts(&self) -> bool {
        self.locked || self.has_bans()
    }

    pub(crate) fn has_bans(&self) -> bool {
        !self.bans.is_empty()
    }

    /// Ban the account of a character. Says nothing about other characters of
    /// that account, even if one of them is banned already.
    pub(crate) fn ban(&mut self, account: &str, name: &str) -> Result<(), String> {
        let mut bans = self.bans.iter();
        // Another account can have had a character with this name before.
        if bans.any(|ban| ban.account == account && ban.name == name) {
            return Err("That player is banned already.".into());
        }
        if self.bans.len() >= MAX_BANS {
            return Err("Your allegiance can't ban any more players.".into());
        }
        self.bans.push(Ban {
            account: account.into(),
            name: name.into(),
        });
        Ok(())
    }

    /// End the ban of the character called `name`, in any case, and of others
    /// that had this name before. Returns the name.
    pub(crate) fn unban(&mut self, name: &str) -> Result<String, String> {
        let name = name.trim();
        let has_name = |ban: &mut Ban| ban.name.eq_ignore_ascii_case(name);
        let ended = self.bans.extract_if(.., has_name).last();
        let ended = ended.ok_or("That player isn't banned from your allegiance.")?;
        Ok(ended.name)
    }

    pub(crate) fn describe_bans(&self) -> String {
        if self.bans.is_empty() {
            return "Nobody is banned from your allegiance.".into();
        }
        let names: Vec<&str> = self.bans.iter().map(|ban| &*ban.name).collect();
        format!("Banned from your allegiance:\n{}", names.join("\n"))
    }

    pub(crate) fn is_gagged(&self, id: u32) -> bool {
        self.gags.contains_key(&id)
    }

    pub(crate) fn gag(&mut self, now: f64, id: u32) -> Result<(), String> {
        if self.is_gagged(id) {
            return Err("That player is gagged already.".into());
        }
        self.gags.insert(id, now + GAG_TIME);
        Ok(())
    }

    pub(crate) fn ungag(&mut self, id: u32) -> Result<(), String> {
        let gag = self.gags.remove(&id);
        gag.map(|_| ())
            .ok_or_else(|| "That player isn't gagged.".into())
    }

    /// End the gags that are over at `now`.
    pub(crate) fn expire(&mut self, now: f64) {
        self.gags.retain(|_, until| now < *until);
    }
}

/// What a member wants to know or change. Players are called by name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Order {
    ShowName,
    SetName(String),
    ClearName,
    ShowMotd,
    SetMotd(String),
    ClearMotd,
    ListOfficers,
    SetOfficer {
        name: String,
        level: u32,
    },
    RemoveOfficer(String),
    ClearOfficers,
    ListTitles,
    SetTitle {
        level: u32,
        title: String,
    },
    ClearTitles,
    ShowLock,
    /// Lock it or not, or `None` for the other of the two.
    SetLock(Option<bool>),
    Approve(String),
    ShowApproved,
    ClearApproved,
    Gag {
        name: String,
        on: bool,
    },
    BootFromChat(String),
    /// Return to allegiance chat after being booted from it.
    RejoinChat,
    /// With all other characters of the account, if `account`.
    Boot {
        name: String,
        account: bool,
    },
    Ban(String),
    Unban(String),
    ListBans,
}

impl Order {
    /// Whether other players get to read what this says.
    pub(crate) fn is_speech(&self) -> bool {
        matches!(
            self,
            Self::SetName(_) | Self::SetMotd(_) | Self::SetTitle { .. }
        )
    }

    /// The lowest level that can give this order, 0 for all members.
    pub(crate) fn level(&self) -> u32 {
        match self {
            Self::ShowName
            | Self::ShowMotd
            | Self::ListOfficers
            | Self::ListTitles
            | Self::ShowLock
            | Self::ShowApproved
            | Self::ListBans
            | Self::RejoinChat => 0,
            Self::SetMotd(_) | Self::ClearMotd | Self::Gag { .. } | Self::BootFromChat(_) => {
                SPEAKER
            }
            Self::SetOfficer { .. }
            | Self::RemoveOfficer(_)
            | Self::SetLock(_)
            | Self::Boot { .. }
            | Self::Ban(_)
            | Self::Unban(_) => SENESCHAL,
            Self::SetName(_)
            | Self::ClearName
            | Self::SetTitle { .. }
            | Self::ClearTitles
            | Self::Approve(_)
            | Self::ClearApproved => CASTELLAN,
            Self::ClearOfficers => MONARCH,
        }
    }

    /// Whether a monarch who lost all vassals can still give this order. It's
    /// about what still counts then: a ban of the only vassal has to end
    /// somehow.
    pub(crate) fn works_alone(&self) -> bool {
        matches!(
            self,
            Self::Unban(_) | Self::ListBans | Self::SetLock(_) | Self::ShowLock
        )
    }

    /// Whom this is about, if they don't have to be a member.
    pub(crate) fn stranger(&self) -> Option<&str> {
        match self {
            Self::Approve(name) | Self::Ban(name) => Some(name.trim()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ban_does_not_tell_about_other_characters_of_the_account() {
        let mut charter = Charter::default();
        charter.ban("a", "One").unwrap();
        charter.ban("a", "Two").unwrap();
        assert!(charter.ban("a", "Two").is_err());
        assert_eq!(charter.unban("one").unwrap(), "One");
        assert!(charter.is_banned("a"), "because of the other one");
        assert!(!charter.is_banned("Two"));
        charter.unban("TWO").unwrap();
        assert!(!charter.has_bans());
        for index in 0..50 {
            charter.ban("b", &format!("Char {index}")).unwrap();
        }
        assert!(charter.ban("c", "One more").is_err());

        // Another account can get the name of a character that was removed.
        let mut charter = Charter::default();
        charter.ban("a", "Bob").unwrap();
        charter.ban("b", "Bob").unwrap();
        assert!(charter.is_banned("b"));
        charter.unban("Bob").unwrap();
        assert!(!charter.has_bans(), "nobody can tell them apart");
    }

    #[test]
    fn unknown_levels_have_no_title_to_change() {
        let mut charter = Charter::default();
        for level in [0, MONARCH, u32::MAX] {
            assert!(charter.set_title(level, "Herald").is_err());
        }
        assert_eq!(charter.title(MONARCH), "Monarch");
        assert_eq!(charter.title(CASTELLAN), "Castellan");
        assert_eq!(charter, Charter::default());
    }

    #[test]
    fn messages_of_the_day_have_a_limit() {
        let mut charter = Charter::default();
        assert!(charter.set_motd(&"a".repeat(1001), "Me").is_err());
        assert!(charter.set_motd("\u{1F40D}", "Me").is_err());
        assert_eq!(charter.motd(), None);
        assert!(charter.set_motd(&"a".repeat(1000), "Me").is_ok());
    }
}
