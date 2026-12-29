//! How stores keep roles, sanctions, the log and reports: the SQL that both
//! database adapters use, so that the tests of the SQLite one also cover what D1
//! runs, and the same in memory.
//!
//! As in `store::auth_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use std::collections::{HashMap, VecDeque};

use super::{Action, Record, Report, Role, Sanction, Sanctions};

/// How much of the log is kept.
const MAX_RECORDS: usize = 10_000;
/// How many reports are kept, so that nobody can fill the disk, and how many by
/// one account, so that nobody can push out what others wrote.
const MAX_REPORTS: usize = 1000;
const MAX_REPORTS_BY_ACCOUNT: usize = 5;
/// How many reports moderators get to read.
pub const RECENT_REPORTS: usize = 10;

pub(crate) fn table(prefix: Option<&str>, name: &str) -> String {
    prefix.map_or(name.into(), |prefix| format!("{prefix}.{name}"))
}

/// A role belongs to an account that exists: it has to have the same creation
/// time. Otherwise someone could register the name of a future admin first.
///
/// Advocates have a table of their own, since databases that already exist have
/// a table for roles that doesn't allow them.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [roles, advocates, sanctions, log, reports] = [
        "account_roles",
        "advocates",
        "sanctions",
        "moderation_log",
        "abuse_reports",
    ]
    .map(|name| table(prefix, name));
    format!(
        "CREATE TABLE IF NOT EXISTS {roles} (account TEXT PRIMARY KEY, account_created_at REAL NOT NULL, role TEXT NOT NULL CHECK (role IN ('moderator', 'admin'))); CREATE TABLE IF NOT EXISTS {advocates} (account TEXT PRIMARY KEY, account_created_at REAL NOT NULL); CREATE TABLE IF NOT EXISTS {sanctions} (account TEXT NOT NULL, kind TEXT NOT NULL CHECK (kind IN ('ban', 'gag')), until REAL, reason TEXT NOT NULL, PRIMARY KEY (account, kind)); CREATE TABLE IF NOT EXISTS {log} (id INTEGER PRIMARY KEY, at REAL NOT NULL, moderator_account TEXT NOT NULL, moderator TEXT NOT NULL, action TEXT NOT NULL, account TEXT NOT NULL, character TEXT NOT NULL, until REAL, reason TEXT NOT NULL); CREATE TABLE IF NOT EXISTS {reports} (id INTEGER PRIMARY KEY, at REAL NOT NULL, account TEXT NOT NULL, character TEXT NOT NULL, reported_account TEXT, reported TEXT NOT NULL, complaint TEXT NOT NULL);"
    )
}

/// Parameter: account. Returns `role`, or nothing for a player. A higher role
/// counts more than being an advocate.
pub fn get_role(prefix: Option<&str>) -> String {
    let [roles, advocates, accounts] =
        ["account_roles", "advocates", "accounts"].map(|name| table(prefix, name));
    let account = "a.name = r.account AND a.created_at = r.account_created_at";
    format!(
        "SELECT r.role AS role, 1 AS rank FROM {roles} r JOIN {accounts} a ON {account} WHERE r.account = ?1 UNION ALL SELECT 'advocate', 2 FROM {advocates} r JOIN {accounts} a ON {account} WHERE r.account = ?1 ORDER BY rank LIMIT 1"
    )
}

/// Give `account` this role instead of what it had. Does nothing if there's no
/// such account. These have to run in one transaction, in this order.
pub fn set_role<'a>(prefix: Option<&str>, account: &'a str, role: Role) -> Vec<Statement<'a>> {
    let [roles, advocates, accounts] =
        ["account_roles", "advocates", "accounts"].map(|name| table(prefix, name));
    let account = Value::Text(account);
    let mut statements: Vec<Statement> = [&roles, &advocates]
        .map(|table| {
            let sql = format!("DELETE FROM {table} WHERE account = ?1");
            (sql, vec![account])
        })
        .into();
    match role {
        Role::Player => {}
        Role::Advocate => statements.push((
            format!(
                "INSERT INTO {advocates} (account, account_created_at) SELECT name, created_at FROM {accounts} WHERE name = ?1"
            ),
            vec![account],
        )),
        Role::Moderator | Role::Admin => statements.push((
            format!(
                "INSERT INTO {roles} (account, account_created_at, role) SELECT name, created_at, ?2 FROM {accounts} WHERE name = ?1"
            ),
            vec![account, Value::Text(role.as_str())],
        )),
    }
    statements
}

/// Parameter: account. Returns `kind`, `until` and `reason`.
pub fn get_sanctions(prefix: Option<&str>) -> String {
    let sanctions = table(prefix, "sanctions");
    format!("SELECT kind, until, reason FROM {sanctions} WHERE account = ?1")
}

/// Turn what `get_sanctions` returned into `Sanctions`.
pub fn to_sanctions(rows: impl IntoIterator<Item = (String, Sanction)>) -> Sanctions {
    let mut sanctions = Sanctions::default();
    for (kind, sanction) in rows {
        match &kind[..] {
            "ban" => sanctions.ban = Some(sanction),
            _ => sanctions.gag = Some(sanction),
        }
    }
    sanctions
}

/// A value for a statement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Null,
    Number(f64),
    Text(&'a str),
}

impl From<Option<f64>> for Value<'_> {
    fn from(number: Option<f64>) -> Self {
        number.map_or(Self::Null, Self::Number)
    }
}

/// SQL with its parameters.
pub type Statement<'a> = (String, Vec<Value<'a>>);

/// Log what `record` says, and do it, if the moderator may as `role`. These have
/// to run in one transaction, in this order. The first one changes a row only if
/// they may, and nothing else happens otherwise.
pub fn moderate<'a>(prefix: Option<&str>, role: Role, record: &'a Record) -> Vec<Statement<'a>> {
    let [sanctions, log, roles, accounts] =
        ["sanctions", "moderation_log", "account_roles", "accounts"]
            .map(|name| table(prefix, name));
    let enough = match role {
        Role::Admin => "'admin'",
        _ => "'moderator', 'admin'",
    };
    // Whether the account in this parameter has at least `role`.
    let has_role = |parameter| {
        format!(
            "EXISTS (SELECT 1 FROM {roles} r JOIN {accounts} a ON a.name = r.account AND a.created_at = r.account_created_at WHERE r.account = {parameter} AND r.role IN ({enough}))"
        )
    };
    let (moderator_has_role, target_has_role) = (has_role("?2"), has_role("?5"));
    let impose = |kind| {
        (
            format!(
                "INSERT OR REPLACE INTO {sanctions} (account, kind, until, reason) SELECT ?1, ?2, ?3, ?4 WHERE changes() = 1"
            ),
            vec![
                Value::Text(&record.account),
                Value::Text(kind),
                record.until.into(),
                Value::Text(&record.reason),
            ],
        )
    };
    let lift = |kind| {
        (
            format!("DELETE FROM {sanctions} WHERE account = ?1 AND kind = ?2 AND changes() = 1"),
            vec![Value::Text(&record.account), Value::Text(kind)],
        )
    };
    let change = match record.action {
        Action::Boot => None,
        Action::Ban => Some(impose("ban")),
        Action::Unban => Some(lift("ban")),
        Action::Gag => Some(impose("gag")),
        Action::Ungag => Some(lift("gag")),
    };
    let mut statements = vec![(
        format!(
            "INSERT INTO {log} (at, moderator_account, moderator, action, account, character, until, reason) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 WHERE {moderator_has_role} AND NOT {target_has_role} AND NOT EXISTS (SELECT 1 FROM {sanctions} WHERE account = ?2 AND (until IS NULL OR until > ?1))"
        ),
        vec![
            Value::Number(record.at),
            Value::Text(&record.moderator_account),
            Value::Text(&record.moderator),
            Value::Text(record.action.as_str()),
            Value::Text(&record.account),
            Value::Text(&record.character),
            record.until.into(),
            Value::Text(&record.reason),
        ],
    )];
    statements.extend(change);
    statements.push((
        format!("DELETE FROM {log} WHERE id <= (SELECT MAX(id) FROM {log}) - {MAX_RECORDS}"),
        Vec::new(),
    ));
    statements
}

/// Add a report, and drop old ones if there are too many. These have to run in
/// one transaction, in this order.
pub fn add_report<'a>(prefix: Option<&str>, report: &'a Report) -> Vec<Statement<'a>> {
    let reports = table(prefix, "abuse_reports");
    let reported_account = report.reported_account.as_deref();
    vec![
        (
            format!(
                "INSERT INTO {reports} (at, account, character, reported_account, reported, complaint) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
            ),
            vec![
                Value::Number(report.at),
                Value::Text(&report.account),
                Value::Text(&report.character),
                reported_account.map_or(Value::Null, Value::Text),
                Value::Text(&report.reported),
                Value::Text(&report.complaint),
            ],
        ),
        (
            format!(
                "DELETE FROM {reports} WHERE account = ?1 AND id NOT IN (SELECT id FROM {reports} WHERE account = ?1 ORDER BY id DESC LIMIT {MAX_REPORTS_BY_ACCOUNT})"
            ),
            vec![Value::Text(&report.account)],
        ),
        // The deletion above leaves gaps, so this can't go by the IDs alone.
        (
            format!(
                "DELETE FROM {reports} WHERE id <= (SELECT id FROM {reports} ORDER BY id DESC LIMIT 1 OFFSET {MAX_REPORTS})"
            ),
            Vec::new(),
        ),
    ]
}

/// Selects the fields of `Report`, in their order. The newest come first.
pub fn recent_reports(prefix: Option<&str>) -> String {
    let reports = table(prefix, "abuse_reports");
    format!(
        "SELECT at, account, character, reported_account, reported, complaint FROM {reports} ORDER BY id DESC LIMIT {RECENT_REPORTS}"
    )
}

/// The same tables for `MemoryStore`.
#[derive(Debug, Default)]
pub(crate) struct Tables {
    pub(crate) roles: HashMap<String, Role>,
    pub(crate) sanctions: HashMap<String, Sanctions>,
    pub(crate) log: VecDeque<Record>,
    reports: VecDeque<Report>,
}

impl Tables {
    /// Returns whether the moderator may do it as `role`. Otherwise, nothing
    /// changes.
    pub(crate) fn moderate(&mut self, role: Role, record: &Record) -> bool {
        let has_role = |account| self.roles.get(account).is_some_and(|it| *it >= role);
        let is_restricted = self
            .sanctions
            .get(&record.moderator_account)
            .is_some_and(|it| {
                let mut sanctions = it.ban.iter().chain(&it.gag);
                sanctions.any(|sanction| sanction.is_active(record.at))
            });
        if !has_role(&record.moderator_account) || has_role(&record.account) || is_restricted {
            return false;
        }
        let sanctions = self.sanctions.entry(record.account.clone()).or_default();
        let sanction = Some(Sanction {
            until: record.until,
            reason: record.reason.clone(),
        });
        match record.action {
            Action::Boot => {}
            Action::Ban => sanctions.ban = sanction,
            Action::Unban => sanctions.ban = None,
            Action::Gag => sanctions.gag = sanction,
            Action::Ungag => sanctions.gag = None,
        }
        self.log.push_back(record.clone());
        if self.log.len() > MAX_RECORDS {
            self.log.pop_front();
        }
        true
    }

    pub(crate) fn add_report(&mut self, report: &Report) {
        self.reports.push_back(report.clone());
        let is_theirs = |other: &Report| other.account == report.account;
        if self.reports.iter().filter(|r| is_theirs(r)).count() > MAX_REPORTS_BY_ACCOUNT
            && let Some(oldest) = self.reports.iter().position(is_theirs)
        {
            self.reports.remove(oldest);
        }
        if self.reports.len() > MAX_REPORTS {
            self.reports.pop_front();
        }
    }

    pub(crate) fn recent_reports(&self) -> Vec<Report> {
        let newest = self.reports.iter().rev();
        newest.take(RECENT_REPORTS).cloned().collect()
    }
}
