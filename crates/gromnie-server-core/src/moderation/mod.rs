//! Keeping order: who may moderate, what they can type, and how long it lasts.
//!
//! Nobody is a moderator unless the operator says so, outside of the game.
//! Nothing that a client sends changes a role. See `store` for how that's kept.

mod accounts;
mod channels;
pub mod store;

pub(crate) use accounts::{Accounts, Login, Order};
pub(crate) use channels::{AUDIT, Roles, StaffChannel};

/// The longest that something can last, unless it's forever: 10 years.
const MAX_SECONDS: u32 = 3650 * DAY;
const MINUTE: u32 = 60;
const HOUR: u32 = 60 * MINUTE;
const DAY: u32 = 24 * HOUR;
/// How long a gag lasts if the moderator doesn't say. It's the same in retail.
const DEFAULT_GAG: Lasting = Lasting(Some(5 * MINUTE));

const MAX_NAME: usize = 64;
const MAX_REASON: usize = 200;
const MAX_COMPLAINT: usize = 500;

/// What an account may do. The order matters: people can only act on accounts
/// with a lower role than theirs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    #[default]
    Player,
    /// Can use some of the channels for staff.
    Advocate,
    /// Can act on players.
    Moderator,
    /// Can act on moderators too.
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Advocate => "advocate",
            Self::Moderator => "moderator",
            Self::Admin => "admin",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let roles = [Self::Player, Self::Advocate, Self::Moderator, Self::Admin];
        roles.into_iter().find(|role| role.as_str() == name)
    }
}

/// Something that an account isn't allowed to do for a while.
#[derive(Clone, Debug, PartialEq)]
pub struct Sanction {
    /// When it ends, in seconds, or `None` if it doesn't.
    pub until: Option<f64>,
    pub reason: String,
}

impl Sanction {
    pub(crate) fn is_active(&self, now: f64) -> bool {
        self.until.is_none_or(|until| until > now)
    }

    /// Like "for 5 minutes", counted from `now`, or "forever".
    pub(crate) fn describe(&self, now: f64) -> String {
        match self.until {
            Some(until) => format!("for {}", describe_seconds(until - now)),
            None => "forever".into(),
        }
    }
}

/// What's in force against an account. These can have ended already.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sanctions {
    /// It can't log in.
    pub ban: Option<Sanction>,
    /// It can't talk.
    pub gag: Option<Sanction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Boot,
    Ban,
    Unban,
    Gag,
    Ungag,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Boot => "boot",
            Self::Ban => "ban",
            Self::Unban => "unban",
            Self::Gag => "gag",
            Self::Ungag => "ungag",
        }
    }
}

/// Something that a moderator did. This goes into the log that stores keep.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub at: f64,
    pub moderator_account: String,
    /// The character that the moderator played.
    pub moderator: String,
    pub action: Action,
    /// The account that it happened to.
    pub account: String,
    /// The character that the moderator named.
    pub character: String,
    /// When it ends, for a ban or a gag that does.
    pub until: Option<f64>,
    pub reason: String,
}

/// A player's complaint about another.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub at: f64,
    pub account: String,
    pub character: String,
    /// The reported character's account, if there's one such character.
    pub reported_account: Option<String>,
    pub reported: String,
    pub complaint: String,
}

impl Report {
    /// `None` if something is missing.
    pub(crate) fn new(
        at: f64,
        (account, character): (&str, &str),
        text: (&str, &str),
    ) -> Option<Self> {
        let (reported, complaint) = (clean(text.0, MAX_NAME), clean(text.1, MAX_COMPLAINT));
        (!reported.is_empty() && !complaint.is_empty()).then(|| Self {
            at,
            account: account.into(),
            character: character.into(),
            reported_account: None,
            reported,
            complaint,
        })
    }

    /// One line for moderators. It doesn't show accounts.
    pub(crate) fn describe(&self, now: f64) -> String {
        let reported = match self.reported_account {
            Some(_) => self.reported.clone(),
            None => format!("{:?} (not found)", self.reported),
        };
        let age = describe_seconds(now - self.at);
        format!(
            "{age} ago, {} about {reported}: {}",
            self.character, self.complaint
        )
    }
}

/// How long something lasts, in seconds, or `None` if that's forever.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lasting(Option<u32>);

impl Lasting {
    /// Parse a time like `30m`, `12h` or `7d`, or `forever`.
    fn parse(text: &str) -> Option<Self> {
        if text.eq_ignore_ascii_case("forever") {
            return Some(Self(None));
        }
        let text = text.to_ascii_lowercase();
        let units = [('m', MINUTE), ('h', HOUR), ('d', DAY)];
        let (count, unit) = units
            .iter()
            .find_map(|(suffix, unit)| Some((text.strip_suffix(*suffix)?, *unit)))?;
        // Parsing accepts a plus sign.
        if !count.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let seconds = count.parse::<u32>().ok()?.checked_mul(unit)?;
        (1..=MAX_SECONDS)
            .contains(&seconds)
            .then_some(Self(Some(seconds)))
    }

    pub(crate) fn end(self, now: f64) -> Option<f64> {
        self.0.map(|seconds| now + f64::from(seconds))
    }
}

/// What a moderator can ask for. All of it is about the account of a character.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    /// A change to the account of the character with this name.
    Act {
        action: Action,
        name: String,
        lasting: Lasting,
        reason: String,
    },
    /// Read the latest reports.
    Reports,
}

#[derive(Debug, PartialEq)]
pub(crate) enum CommandError {
    Unknown,
    /// It's one, but not used like this.
    Usage(&'static str),
}

const TIMES: &str = "Times are like 30m, 12h or 7d, up to 3650d, or forever.";

impl Command {
    /// The command in what someone said, if it's meant to be one. Then nobody
    /// else should hear it, even if it's misspelled.
    pub(crate) fn find(speech: &str) -> Option<&str> {
        let command = trim_invisible(speech).strip_prefix(['@', '/'])?;
        Some(trim_invisible(command))
    }

    pub(crate) fn parse(command: &str) -> Result<Self, CommandError> {
        let (word, rest) = command
            .split_once(char::is_whitespace)
            .unwrap_or((command, ""));
        let (action, usage) = match &word.to_ascii_lowercase()[..] {
            "reports" => return Ok(Self::Reports),
            "boot" => (Action::Boot, "Usage: @boot character[, reason]"),
            "ban" => (Action::Ban, "Usage: @ban character, time[, reason]."),
            "unban" => (Action::Unban, "Usage: @unban character"),
            "gag" => (Action::Gag, "Usage: @gag character[, time[, reason]]."),
            "ungag" => (Action::Ungag, "Usage: @ungag character"),
            _ => return Err(CommandError::Unknown),
        };
        let usage = CommandError::Usage(usage);
        // Character names can't have commas.
        let (name, rest) = split_comma(rest);
        let name = name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(usage);
        }
        let (lasting, reason) = match action {
            Action::Boot => (Lasting(None), rest),
            Action::Ban | Action::Gag => {
                let (time, reason) = split_comma(rest.unwrap_or_default());
                let lasting = match time.trim() {
                    "" if action == Action::Gag => Some(DEFAULT_GAG),
                    time => Lasting::parse(time),
                };
                (lasting.ok_or(usage)?, reason)
            }
            Action::Unban | Action::Ungag if rest.is_some() => return Err(usage),
            Action::Unban | Action::Ungag => (Lasting(None), None),
        };
        Ok(Self::Act {
            action,
            name: name.into(),
            lasting,
            reason: clean(reason.unwrap_or_default(), MAX_REASON),
        })
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // This is also what everyone who isn't a moderator is told, whatever
            // they type.
            Self::Unknown => f.write_str("Unknown command."),
            Self::Usage(usage) if usage.contains("time") => write!(f, "{usage} {TIMES}"),
            Self::Usage(usage) => f.write_str(usage),
        }
    }
}

fn split_comma(text: &str) -> (&str, Option<&str>) {
    match text.split_once(',') {
        Some((first, rest)) => (first, Some(rest)),
        None => (text, None),
    }
}

/// Drop everything from the start of `text` that players wouldn't see.
fn trim_invisible(text: &str) -> &str {
    text.trim_start_matches(|c: char| {
        c.is_whitespace()
            || c.is_control()
            || matches!(
                c,
                '\u{AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}'
            )
    })
}

/// Whether something that shows text could start another line at this character,
/// or do something else than show it.
pub(crate) fn is_break(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// `text` as at most `max` characters on one line, so that it can't pass for
/// more than one line of a log or of chat.
fn clean(text: &str, max: usize) -> String {
    let line = text.replace(is_break, " ");
    let line: String = line.trim().chars().take(max).collect();
    line.trim_end().into()
}

/// Rounds up, so that it never says that something is over when it isn't.
fn describe_seconds(seconds: f64) -> String {
    let (unit, name) = if seconds > f64::from(2 * DAY) {
        (DAY, "day")
    } else if seconds > f64::from(2 * HOUR) {
        (HOUR, "hour")
    } else {
        (MINUTE, "minute")
    };
    let count = (seconds / f64::from(unit)).ceil().max(1.0);
    let plural = if count == 1.0 { "" } else { "s" };
    format!("{count} {name}{plural}")
}

/// What Login_AccountBanned says: how many seconds are left, and what follows
/// "You have been banned until" and the date, or "You have been banned from
/// Asheron's Call" if it's 0.
///
/// According to ACE and to the decompiled client, it's not a timestamp, as
/// asheron-rs has it. The client adds it to the time in 32 bits, and can't
/// handle dates after January 2038.
pub(crate) fn ban_notice(ban: &Sanction, now: f64) -> (u32, String) {
    let reason = suffix(&ban.reason);
    let Some(until) = ban.until else {
        return (0, reason);
    };
    if until > f64::from(i32::MAX - DAY as i32) {
        return (0, format!(" {}{reason}", ban.describe(now)));
    }
    ((until - now).ceil().max(1.0) as u32, reason)
}

/// `reason` as the end of a sentence, if there is one.
pub(crate) fn suffix(reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else {
        format!(" - {reason}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(action: Action, lasting: Lasting, reason: &str) -> Result<Command, CommandError> {
        Ok(Command::Act {
            action,
            name: "Bob the Bold".into(),
            lasting,
            reason: reason.into(),
        })
    }

    #[test]
    fn commands_are_found_behind_anything_invisible() {
        for speech in [
            "@boot Bob",
            "/boot Bob",
            " \t@boot Bob",
            "\u{A0}\u{AD}\0@ \u{AD}boot Bob",
        ] {
            assert_eq!(Command::find(speech), Some("boot Bob"), "{speech:?}");
        }
        assert_eq!(Command::find("@"), Some(""));
        for speech in ["", "boot Bob", "Mail bob@boot", "-@boot Bob"] {
            assert_eq!(Command::find(speech), None, "{speech:?}");
        }
    }

    #[test]
    fn commands_are_parsed() {
        let week = Lasting(Some(7 * DAY));
        let forever = Lasting(None);
        for (text, expected) in [
            ("boot Bob the Bold", act(Action::Boot, forever, "")),
            (
                "BooT  Bob the Bold , a, b",
                act(Action::Boot, forever, "a, b"),
            ),
            ("ban\u{A0}Bob the Bold,7d", act(Action::Ban, week, "")),
            ("ban Bob the Bold, 7D, spam", act(Action::Ban, week, "spam")),
            ("ban Bob the Bold, Forever,", act(Action::Ban, forever, "")),
            ("unban Bob the Bold", act(Action::Unban, forever, "")),
            ("gag Bob the Bold", act(Action::Gag, DEFAULT_GAG, "")),
            ("gag Bob the Bold,, x", act(Action::Gag, DEFAULT_GAG, "x")),
            ("gag Bob the Bold, 7d", act(Action::Gag, week, "")),
            ("ungag Bob the Bold", act(Action::Ungag, forever, "")),
            ("Reports", Ok(Command::Reports)),
        ] {
            assert_eq!(Command::parse(text), expected, "{text}");
        }
        for text in ["", "bann Bob, 7d", "b\u{AD}an Bob, 7d", "ban, 7d"] {
            assert_eq!(Command::parse(text), Err(CommandError::Unknown), "{text}");
        }
        for text in [
            "boot",
            "boot ,x",
            "ban Bob",
            "ban Bob, spam",
            "gag Bob, x",
            "unban Bob, x",
        ] {
            let result = Command::parse(text);
            assert!(
                matches!(result, Err(CommandError::Usage(_))),
                "{text}: {result:?}"
            );
        }
        assert!(Command::parse(&format!("boot {}", "a".repeat(MAX_NAME + 1))).is_err());
    }

    #[test]
    fn times_cannot_overflow() {
        assert_eq!(Lasting::parse("3650d"), Some(Lasting(Some(MAX_SECONDS))));
        for text in [
            "",
            "d",
            "0m",
            "-1d",
            "+1d",
            "1.5h",
            "NaN",
            "inf",
            "1e9d",
            "5",
            "5s",
            "1 d",
            "3651d",
            "49711d",
            "4294967295m",
            "4294967296m",
            "99999999999999999999d",
        ] {
            assert_eq!(Lasting::parse(text), None, "{text}");
        }
        assert_eq!(Lasting(Some(90)).end(10.0), Some(100.0));
        assert_eq!(Lasting(None).end(10.0), None);
    }

    #[test]
    fn times_are_rounded_up() {
        for (seconds, expected) in [
            (-5.0, "1 minute"),
            (1.0, "1 minute"),
            (61.0, "2 minutes"),
            (7200.0, "120 minutes"),
            (7201.0, "3 hours"),
            (604_800.0, "7 days"),
        ] {
            assert_eq!(describe_seconds(seconds), expected);
        }
    }

    #[test]
    fn text_from_players_stays_on_one_short_line() {
        assert_eq!(clean(" a\r\nb\0c\u{85}d\u{2028}e ", 100), "a  b c d e");
        assert_eq!(clean(&"é".repeat(300), 200), "é".repeat(200));
        assert_eq!(clean("\n\t", 10), "");
    }

    #[test]
    fn a_ban_notice_fits_the_client() {
        let now = 1_800_000_000.0;
        let ban = |until| Sanction {
            until,
            reason: "spam".into(),
        };
        let notice = |until| ban_notice(&ban(until), now);
        assert_eq!(notice(Some(now + 59.5)), (60, " - spam".into()));
        assert_eq!(notice(Some(now)), (1, " - spam".into()));
        assert_eq!(notice(None), (0, " - spam".into()));
        // The client would crash on this date.
        let far = notice(Some(now + f64::from(MAX_SECONDS) * 1.2));
        assert_eq!(far, (0, " for 4380 days - spam".into()));
    }

    #[test]
    fn roles_are_ordered_and_have_names() {
        let roles = [Role::Player, Role::Advocate, Role::Moderator, Role::Admin];
        assert!(roles.is_sorted());
        for role in roles {
            assert_eq!(Role::from_name(role.as_str()), Some(role));
        }
        assert_eq!(Role::from_name("Admin"), None);
    }
}
