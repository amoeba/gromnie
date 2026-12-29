//! Which AT Protocol identities own which accounts.
//!
//! A login ticket says who someone is, and this says where that lets them in. Whoever signs
//! tickets has no say in it. An identity can have many accounts, and an account has one at
//! most.
//!
//! Both database adapters use the SQL here, so that the tests of the SQLite one also cover
//! what D1 runs. As in `store::auth_schema`, `prefix` is the alias of an attached SQLite
//! database, or `None` for D1.

use crate::moderation::store::{Statement, Value, table};

/// The longest that fits into a ticket.
const MAX_BYTES: usize = u8::MAX as usize;

/// Check a DID, the permanent name of an identity. Unlike it, a handle can change hands.
/// This is the syntax from <https://atproto.com/specs/did>, but it allows longer ones.
pub fn check_did(did: &str) -> Result<(), String> {
    let mut parts = did.splitn(3, ':');
    let (scheme, method, id) = (parts.next(), parts.next(), parts.next());
    let method = method.unwrap_or_default();
    let id = id.unwrap_or_default();
    let is_method = !method.is_empty() && method.bytes().all(|c| c.is_ascii_lowercase());
    let allowed = |c: u8| c.is_ascii_alphanumeric() || b"._:%-".contains(&c);
    let is_id = !id.is_empty() && id.bytes().all(allowed) && !id.ends_with([':', '%']);
    if scheme != Some("did") || !is_method || !is_id {
        return Err(format!(
            "{did:?} is no DID. Those start with \"did:\". A handle isn't one"
        ));
    }
    if did.len() > MAX_BYTES {
        return Err(format!("that DID is longer than {MAX_BYTES} bytes"));
    }
    Ok(())
}

/// A link belongs to an account that exists, as a role does: it has to have the same
/// creation time.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let links = table(prefix, "linked_accounts");
    format!(
        "CREATE TABLE IF NOT EXISTS {links} (account TEXT PRIMARY KEY, account_created_at REAL NOT NULL, did TEXT NOT NULL);"
    )
}

/// Parameter: account. Returns `did`, or nothing if the account isn't linked.
pub fn get_did(prefix: Option<&str>) -> String {
    let [links, accounts] = ["linked_accounts", "accounts"].map(|name| table(prefix, name));
    format!(
        "SELECT l.did AS did FROM {links} l JOIN {accounts} a ON a.name = l.account AND a.created_at = l.account_created_at WHERE l.account = ?1"
    )
}

/// Link `account` to `did` instead of what it was linked to. Changes nothing if there's no
/// such account.
pub fn link<'a>(prefix: Option<&str>, account: &'a str, did: &'a str) -> Vec<Statement<'a>> {
    let [links, accounts] = ["linked_accounts", "accounts"].map(|name| table(prefix, name));
    let sql = format!(
        "INSERT OR REPLACE INTO {links} (account, account_created_at, did) SELECT name, created_at, ?2 FROM {accounts} WHERE name = ?1"
    );
    vec![(sql, vec![Value::Text(account), Value::Text(did)])]
}

/// Changes nothing if `account` isn't linked.
pub fn unlink<'a>(prefix: Option<&str>, account: &'a str) -> Vec<Statement<'a>> {
    let links = table(prefix, "linked_accounts");
    let sql = format!("DELETE FROM {links} WHERE account = ?1");
    vec![(sql, vec![Value::Text(account)])]
}

/// Add an account that's linked from the start, unless there's one with this name. These
/// have to run in one transaction, in this order. The first one changes a row only if the
/// account is new.
pub fn create_account<'a>(
    prefix: Option<&str>,
    name: &'a str,
    password_hash: &'a str,
    created_at: f64,
    did: &'a str,
) -> Vec<Statement<'a>> {
    let [links, accounts] = ["linked_accounts", "accounts"].map(|name| table(prefix, name));
    let (name, created_at) = (Value::Text(name), Value::Number(created_at));
    vec![
        (
            format!(
                "INSERT OR REPLACE INTO {links} (account, account_created_at, did) SELECT ?1, ?2, ?3 WHERE NOT EXISTS (SELECT 1 FROM {accounts} WHERE name = ?1)"
            ),
            vec![name, created_at, Value::Text(did)],
        ),
        (
            format!(
                "INSERT OR IGNORE INTO {accounts} (name, password_hash, created_at) VALUES (?1, ?2, ?3)"
            ),
            vec![name, Value::Text(password_hash), created_at],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dids_are_not_handles() {
        let long = |bytes: usize| format!("did:web:{}", "a".repeat(bytes - 8));
        for did in [
            "did:plc:ewvi7nxzyoun6zhxrhs64oiz",
            "did:web:example.org",
            "did:web:localhost%3A1234",
            &long(255),
        ] {
            assert_eq!(check_did(did), Ok(()), "{did}");
        }
        for wrong in [
            "",
            "bob.example.org",
            "did",
            "did:plc",
            "did:plc:",
            "did::x",
            "did:PLC:x",
            "DID:plc:x",
            "did:web:x:",
            "did:web:x%",
            "did:web:x/y",
            "did:web:x\n",
            " did:web:x",
            &long(256),
        ] {
            assert!(check_did(wrong).is_err(), "{wrong:?}");
        }
    }
}
