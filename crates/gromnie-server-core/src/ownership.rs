//! Who owns which house, and buying and abandoning one.
//!
//! Paying and getting the house is one change in the store, so nobody can pay for a
//! house that they don't get, and two players can't buy the same one. This includes the
//! SQL that both database adapters use. As in `store::shard_schema`, `prefix` is the
//! alias of an attached SQLite database, or `None` for D1.

use serde::Deserialize;

use crate::items::deals::Deal;
use crate::items::store::{
    self as items, Moved, MovedRow, change_items, has_all, move_parameters, remove_gone,
};
use crate::npcs::table_name;
use crate::store::StoreError;

/// How long an account has to wait after buying a house before it can buy another, in
/// seconds: 30 days, as the text for `WeenieError::YouMustWaitToPurchaseHouse` says. It
/// also counts if the first was abandoned.
///
/// TODO: this doesn't apply to apartments, once there are any.
pub const WAIT: u32 = 30 * 24 * 60 * 60;

/// A house that somebody owns.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OwnedHouse {
    /// Retail's number for the house.
    pub house: u32,
    /// The character
    pub owner: u32,
    pub owner_name: String,
    pub account: String,
    /// When, in seconds.
    pub bought_at: u32,
}

/// A planned purchase, for `Store::buy_house`.
#[derive(Clone, Debug, PartialEq)]
pub struct Purchase {
    pub house: u32,
    /// The time, in seconds.
    pub now: u32,
    /// What the buyer pays.
    pub deal: Deal,
}

fn tables(prefix: Option<&str>) -> [String; 3] {
    ["owned_houses", "house_purchases", "characters"].map(|name| table_name(prefix, name))
}

/// `is_new` is only set while `buy` runs. `house_purchases` has when each account last
/// bought a house, also if it doesn't have it anymore.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [owned, purchases, _] = tables(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {owned} (house INTEGER PRIMARY KEY, owner INTEGER NOT NULL UNIQUE, bought_at INTEGER NOT NULL, is_new INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS {purchases} (account TEXT PRIMARY KEY, bought_at INTEGER NOT NULL);"
    )
}

/// Selects the fields of `OwnedHouse`, in their order.
pub fn list(prefix: Option<&str>) -> String {
    let [owned, _, characters] = tables(prefix);
    format!(
        "SELECT o.house, o.owner, c.name AS owner_name, c.account, o.bought_at FROM {owned} o JOIN {characters} c ON c.id = o.owner ORDER BY o.house"
    )
}

/// Selects `bought_at`. Parameter: the account.
pub fn last_purchase(prefix: Option<&str>) -> String {
    let [_, purchases, _] = tables(prefix);
    format!("SELECT bought_at FROM {purchases} WHERE account = ?1")
}

/// Removes the house of a character, and returns its `house`. Parameter: the character.
pub fn abandon(prefix: Option<&str>) -> String {
    let [owned, ..] = tables(prefix);
    format!("DELETE FROM {owned} WHERE owner = ?1 RETURNING house")
}

/// Statements that have to run in one transaction, in this order. The first gives the
/// buyer the house, with a mark, if everything allows it. The others only do something
/// if there's a mark: changing the items, which returns a `MovedRow` for each, removing
/// what's gone, noting when the account bought it, and removing the mark.
///
/// The mark is there because owning the house alone doesn't prove anything: someone who
/// buys it twice at once must not pay twice.
///
/// Parameters:
///
/// 1. The buyer, the house, the time, and the first two of `item_parameters`. Returns a
///    row if it did something.
/// 2. The house, and all three of `item_parameters`.
/// 3. None.
/// 4. The house.
/// 5. The house.
pub fn buy(prefix: Option<&str>) -> [String; 5] {
    let [owned, purchases, characters] = tables(prefix);
    let had_all = has_all(prefix, "?4", "?5");
    let account = format!("(SELECT account FROM {characters} WHERE id = ?1)");
    [
        format!(
            "INSERT INTO {owned} (house, owner, bought_at, is_new) SELECT ?2, ?1, ?3, 1 WHERE {account} IS NOT NULL AND NOT EXISTS (SELECT 1 FROM {owned} WHERE house = ?2) AND NOT EXISTS (SELECT 1 FROM {owned} o JOIN {characters} c ON c.id = o.owner WHERE c.account = {account}) AND NOT EXISTS (SELECT 1 FROM {purchases} WHERE account = {account} AND bought_at + {WAIT} > ?3) AND {had_all} RETURNING house"
        ),
        change_items(
            prefix,
            ["?2", "?3", "?4"],
            &format!("EXISTS (SELECT 1 FROM {owned} WHERE house = ?1 AND is_new = 1)"),
        ),
        remove_gone(prefix),
        format!(
            "INSERT INTO {purchases} (account, bought_at) SELECT c.account, o.bought_at FROM {owned} o JOIN {characters} c ON c.id = o.owner WHERE o.house = ?1 AND o.is_new = 1 ON CONFLICT (account) DO UPDATE SET bought_at = excluded.bought_at"
        ),
        format!("UPDATE {owned} SET is_new = 0 WHERE house = ?1 AND is_new = 1"),
    ]
}

/// The parameters about items: see `buy`.
pub fn item_parameters(buyer: u32, purchase: &Purchase) -> [String; 3] {
    move_parameters(buyer, purchase.deal.change())
}

/// Whether `buy` did it, from whether its first statement returned a row, and what the
/// second did.
pub fn bought(purchase: &Purchase, is_new: bool, rows: &[MovedRow]) -> Result<bool, StoreError> {
    if !is_new && rows.is_empty() {
        return Ok(false);
    }
    let paid: Option<Moved> = items::moved(purchase.deal.change(), rows)?;
    if paid.is_some() != is_new {
        return Err(StoreError::new("a house was only paid in part"));
    }
    Ok(is_new)
}
