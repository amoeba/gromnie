//! Squelches: whom a player doesn't want to hear.
//!
//! This is only the rules, which are those of ACE. `crate::world` applies them
//! to messages, and they're saved with the rest of the character.

use serde::{Deserialize, Serialize};

/// How many squelches a player can have. The client gets all of them whenever
/// one changes.
const MAX_SQUELCHES: usize = 100;

/// What the client calls all kinds of messages.
const ALL: u32 = 1;

pub(crate) const SPEECH: Kinds = Kinds(1 << 2);
pub(crate) const TELL: Kinds = Kinds(1 << 3);
pub(crate) const EMOTE: Kinds = Kinds(1 << 12);
pub(crate) const APPRAISAL: Kinds = Kinds(1 << 16);
pub(crate) const ALLEGIANCE: Kinds = Kinds(1 << 18);
pub(crate) const FELLOWSHIP: Kinds = Kinds(1 << 19);
/// Only a squelch of everything covers chat channels.
pub(crate) const EVERYTHING: Kinds = Kinds(u32::MAX);

/// The kinds of messages that can be squelched, by the client's numbers.
const NAMES: [(u32, &str); 14] = [
    (2, "Speech"),
    (3, "Tell"),
    (6, "Combat"),
    (7, "Magic"),
    (12, "Emote"),
    (16, "Appraisal"),
    (17, "Spellcasting"),
    (18, "Allegiance"),
    (19, "Fellowship"),
    (21, "CombatEnemy"),
    (22, "CombatSelf"),
    (23, "Recall"),
    (24, "Craft"),
    (25, "Salvaging"),
];

/// A set of kinds of messages, with one bit for each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Kinds(pub(crate) u32);

impl Kinds {
    /// Every kind that has a name.
    fn named() -> u32 {
        NAMES.iter().fold(0, |bits, (kind, _)| bits | 1 << kind)
    }

    /// Find what a client's number stands for, with its name unless that's all
    /// kinds.
    fn parse(kind: u32) -> Result<(Self, Option<&'static str>), String> {
        match NAMES.iter().find(|(number, _)| *number == kind) {
            Some((_, name)) => Ok((Self(1 << kind), Some(name))),
            None if kind == ALL => Ok((EVERYTHING, None)),
            None => Err("That kind of message can't be squelched.".into()),
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Add or remove a kind, by the client's number, where these are what a
    /// player doesn't want to hear from anyone. Returns what to tell the
    /// player, as an error if nothing changed.
    pub(crate) fn change(&mut self, add: bool, kind: u32) -> Result<String, String> {
        let (kinds, name) = Self::parse(kind)?;
        let changed = if add {
            self.with(kinds)
        } else {
            self.without(kinds)
        };
        let done = if add { "squelched" } else { "unsquelched" };
        let (what, has, is) = match name {
            Some(name) => (format!("The {name} channel"), "has", "is"),
            None => ("All messages".into(), "have", "are"),
        };
        if changed == *self {
            return Err(format!("{what} {is} already {done}."));
        }
        *self = changed;
        Ok(format!("{what} {has} been {done}."))
    }

    pub(crate) fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    fn with(self, other: Self) -> Self {
        let bits = self.0 | other.0;
        if bits == Self::named() {
            EVERYTHING
        } else {
            Self(bits)
        }
    }

    fn without(self, other: Self) -> Self {
        let bits = if self == EVERYTHING {
            Self::named()
        } else {
            self.0
        };
        Self(bits & !other.0)
    }
}

/// Who someone is, for squelches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Person<'a> {
    pub(crate) id: u32,
    pub(crate) name: &'a str,
    pub(crate) account: &'a str,
}

/// What a client wants to squelch, or not anymore.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub(crate) add: bool,
    /// The character, or 0 if only the name is known.
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) scope: Scope,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Scope {
    /// One kind of message from the character, by the client's number.
    Character(u32),
    /// Everything from every character of the account.
    Account,
}

impl Change {
    /// Whether this is about the character with this ID and name.
    pub(crate) fn is_about(&self, id: u32, name: &str) -> bool {
        if self.id == 0 {
            name.eq_ignore_ascii_case(self.name.trim())
        } else {
            self.id == id
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Squelch {
    character: u32,
    /// The character's name, so that it's known while they're away.
    name: String,
    kinds: Kinds,
    /// The account, if all of its characters are squelched.
    account: Option<String>,
}

/// Everyone that a player squelched.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Squelches(Vec<Squelch>);

/// A squelched character, as the client is told.
#[derive(Debug, PartialEq)]
pub(crate) struct Entry<'a> {
    pub(crate) id: u32,
    pub(crate) name: &'a str,
    pub(crate) kinds: Kinds,
    pub(crate) account: bool,
}

impl Squelches {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether these keep out such a message from `speaker`.
    pub(crate) fn block(&self, speaker: Person, kinds: Kinds) -> bool {
        self.0.iter().any(|squelch| match &squelch.account {
            Some(account) => account == speaker.account,
            None => squelch.character == speaker.id && squelch.kinds.contains(kinds),
        })
    }

    /// The squelches by character. The client has to know which of them stand
    /// for an account, but never which account.
    pub(crate) fn entries(&self) -> Vec<Entry<'_>> {
        let mut entries: Vec<Entry> = Vec::new();
        for squelch in &self.0 {
            let account = squelch.account.is_some();
            match entries.iter_mut().find(|e| e.id == squelch.character) {
                Some(entry) => {
                    entry.kinds = entry.kinds.with(squelch.kinds);
                    entry.account |= account;
                }
                None => entries.push(Entry {
                    id: squelch.character,
                    name: &squelch.name,
                    kinds: squelch.kinds,
                    account,
                }),
            }
        }
        entries
    }

    /// Do what the player `owner` asked for. `target` is who it's about, if
    /// they exist. Returns what to tell the player, as an error if nothing
    /// changed.
    pub(crate) fn change(
        &mut self,
        change: &Change,
        owner: Person,
        target: Option<Person>,
    ) -> Result<String, String> {
        match change.scope {
            Scope::Character(kind) => {
                let (kinds, name) = Kinds::parse(kind)?;
                let channel = name.map_or(String::new(), |name| format!(" on the {name} channel"));
                if change.add {
                    self.add_character(find(change, target)?, owner, kinds, &channel)
                } else {
                    self.remove_character(change, kinds, &channel)
                }
            }
            Scope::Account if change.add => self.add_account(find(change, target)?, owner),
            Scope::Account => self.remove_account(change, target),
        }
    }

    fn add_character(
        &mut self,
        target: Person,
        owner: Person,
        kinds: Kinds,
        channel: &str,
    ) -> Result<String, String> {
        if target.id == owner.id {
            return Err(YOURSELF.into());
        }
        let name = target.name;
        let mut characters = self.0.iter_mut().filter(|s| s.account.is_none());
        if let Some(squelch) = characters.find(|s| s.character == target.id) {
            if squelch.kinds.contains(kinds) {
                return Err(format!("{name} is already squelched{channel}."));
            }
            squelch.kinds = squelch.kinds.with(kinds);
        } else {
            self.push(target, kinds, None)?;
        }
        Ok(format!("{name} has been squelched{channel}."))
    }

    fn remove_character(
        &mut self,
        change: &Change,
        kinds: Kinds,
        channel: &str,
    ) -> Result<String, String> {
        let index = self
            .0
            .iter()
            .position(|s| s.account.is_none() && change.is_about(s.character, &s.name))
            .ok_or_else(|| not_squelched(change, ""))?;
        let squelch = &mut self.0[index];
        let name = squelch.name.clone();
        if kinds != EVERYTHING && !squelch.kinds.contains(kinds) {
            return Err(format!("{name} is not squelched{channel}."));
        }
        squelch.kinds = squelch.kinds.without(kinds);
        if squelch.kinds == Kinds(0) {
            self.0.remove(index);
        }
        Ok(format!("{name} has been unsquelched{channel}."))
    }

    fn add_account(&mut self, target: Person, owner: Person) -> Result<String, String> {
        if target.account == owner.account {
            return Err(YOURSELF.into());
        }
        let name = target.name;
        let mut accounts = self.0.iter().filter_map(|s| s.account.as_deref());
        if accounts.any(|account| account == target.account) {
            return Err(format!("{name}'s account is already squelched."));
        }
        self.push(target, EVERYTHING, Some(target.account.to_string()))?;
        Ok(format!("{name}'s account has been squelched."))
    }

    fn remove_account(
        &mut self,
        change: &Change,
        target: Option<Person>,
    ) -> Result<String, String> {
        // It can be any character of the account.
        let index = self
            .0
            .iter()
            .position(|squelch| {
                squelch.account.as_deref().is_some_and(|account| {
                    change.is_about(squelch.character, &squelch.name)
                        || target.is_some_and(|target| target.account == account)
                })
            })
            .ok_or_else(|| not_squelched(change, "'s account"))?;
        let squelch = self.0.remove(index);
        let name = target.map_or(squelch.name.as_str(), |target| target.name);
        Ok(format!("{name}'s account has been unsquelched."))
    }

    fn push(
        &mut self,
        target: Person,
        kinds: Kinds,
        account: Option<String>,
    ) -> Result<(), String> {
        if self.0.len() >= MAX_SQUELCHES {
            return Err("You can't squelch any more players.".into());
        }
        self.0.push(Squelch {
            character: target.id,
            name: target.name.to_string(),
            kinds,
            account,
        });
        Ok(())
    }
}

const YOURSELF: &str = "You can't squelch yourself!";

fn find<'a>(change: &Change, target: Option<Person<'a>>) -> Result<Person<'a>, String> {
    target.ok_or_else(|| match change.id {
        0 => format!("{} not found.", change.name.trim()),
        _ => "Couldn't find player to squelch.".into(),
    })
}

fn not_squelched(change: &Change, whose: &str) -> String {
    match change.name.trim() {
        "" => "That player is not squelched.".into(),
        name => format!("{name}{whose} is not squelched."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: Person = person(1, "Owner", "mine");
    const PEST: Person = person(2, "Pest", "theirs");
    const ALT: Person = person(3, "Alt", "theirs");

    const fn person(id: u32, name: &'static str, account: &'static str) -> Person<'static> {
        Person { id, name, account }
    }

    fn change(
        squelches: &mut Squelches,
        add: bool,
        target: Person,
        scope: Scope,
    ) -> Result<String, String> {
        let change = Change {
            add,
            id: 0,
            name: target.name.into(),
            scope,
        };
        squelches.change(&change, OWNER, Some(target))
    }

    #[test]
    fn kinds_add_up_to_everything_and_back() {
        let mut squelches = Squelches::default();
        for (kind, _) in NAMES {
            assert!(!squelches.block(PEST, EVERYTHING), "{kind}");
            change(&mut squelches, true, PEST, Scope::Character(kind)).unwrap();
        }
        assert!(squelches.block(PEST, EVERYTHING));
        change(&mut squelches, false, PEST, Scope::Character(3)).unwrap();
        assert!(!squelches.block(PEST, TELL));
        assert!(!squelches.block(PEST, EVERYTHING));
        assert!(squelches.block(PEST, SPEECH));

        // Without any left, the character isn't on the list.
        for (kind, _) in NAMES.iter().filter(|(kind, _)| *kind != 3) {
            change(&mut squelches, false, PEST, Scope::Character(*kind)).unwrap();
        }
        assert_eq!(squelches, Squelches::default());
    }

    #[test]
    fn one_entry_covers_a_character_and_its_account() {
        let mut squelches = Squelches::default();
        change(&mut squelches, true, PEST, Scope::Character(3)).unwrap();
        assert!(!squelches.block(ALT, TELL));
        change(&mut squelches, true, PEST, Scope::Account).unwrap();
        assert!(squelches.block(ALT, TELL));
        let mut entry = Entry {
            id: 2,
            name: "Pest",
            kinds: EVERYTHING,
            account: true,
        };
        assert_eq!(squelches.entries(), [entry]);

        // Any of the characters will do.
        assert_eq!(
            change(&mut squelches, false, ALT, Scope::Account),
            Ok("Alt's account has been unsquelched.".into())
        );
        entry = Entry {
            id: 2,
            name: "Pest",
            kinds: TELL,
            account: false,
        };
        assert_eq!(squelches.entries(), [entry]);
    }

    #[test]
    fn a_filter_covers_the_kinds_that_were_added() {
        let mut filter = Kinds::default();
        let squelched = Ok("The Tell channel has been squelched.".into());
        assert_eq!(filter.change(true, 3), squelched);
        assert_eq!(filter, TELL);
        let already = Err("The Tell channel is already squelched.".into());
        assert_eq!(filter.change(true, 3), already);

        let everything = Ok("All messages have been squelched.".into());
        assert_eq!(filter.change(true, ALL), everything);
        assert_eq!(filter, EVERYTHING);
        filter.change(false, 3).unwrap();
        assert!(!filter.contains(TELL) && filter.contains(SPEECH));

        let nothing = Ok("All messages have been unsquelched.".into());
        assert_eq!(filter.change(false, ALL), nothing);
        assert_eq!(filter, Kinds::default());
        let already = Err("All messages are already unsquelched.".into());
        assert_eq!(filter.change(false, ALL), already);
        for kind in [0, 5, 32, u32::MAX] {
            assert!(filter.change(true, kind).is_err(), "{kind}");
        }
        assert_eq!(filter, Kinds::default());
    }

    #[test]
    fn there_is_a_limit() {
        let mut squelches = Squelches::default();
        for id in 0..MAX_SQUELCHES as u32 {
            let target = person(10 + id, "Pest", "theirs");
            change(&mut squelches, true, target, Scope::Character(3)).unwrap();
        }
        let full = Err("You can't squelch any more players.".into());
        let everything = Scope::Character(ALL);
        assert_eq!(change(&mut squelches, true, PEST, everything), full);
        assert_eq!(change(&mut squelches, true, PEST, Scope::Account), full);

        // Those on the list can still change.
        let target = person(10, "Pest", "theirs");
        change(&mut squelches, true, target, everything).unwrap();
        assert!(squelches.block(target, EVERYTHING));
    }
}
