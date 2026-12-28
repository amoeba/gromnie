//! Who owns which house, buying and abandoning one, and its rent.
//!
//! Paying and getting the house is one change in the store, so nobody can pay for a
//! house that they don't get, and two players can't buy the same one. The same goes for
//! rent. This includes the
//! SQL that both database adapters use. As in `store::shard_schema`, `prefix` is the
//! alias of an attached SQLite database, or `None` for D1.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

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

/// How long rent is for, in seconds. Someone who hasn't paid it when that's over loses the
/// house. None of the 1,671 `HouseData` in the retail captures had a period that started
/// longer ago, and the text for owners who haven't paid says 30 days, too.
///
/// TODO: it was 90 days for apartments.
pub const PERIOD: u32 = 30 * 24 * 60 * 60;

/// A house that somebody owns.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnedHouse {
    /// Retail's number for the house.
    pub house: u32,
    /// The character
    pub owner: u32,
    pub owner_name: String,
    pub account: String,
    /// When, in seconds.
    pub bought_at: u32,
    /// See `Rent`.
    pub rent_since: u32,
    pub rent_paid: u32,
    /// Stored as JSON. If that can't be read, nobody else can go in.
    pub access: Access,
}

/// Who else can go into a house, apart from the characters of the owner's account, and
/// what else the owner chose. It's one value in the house's row, so it's gone when the
/// house has no owner anymore.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Access {
    /// Whether everyone can.
    pub is_open: bool,
    /// Characters and their names, by ID. Those who were removed for good stay, as with
    /// friends. Nobody gets their ID again.
    pub guests: BTreeMap<u32, String>,
    /// The guests who can use the chest, too.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub storage: BTreeSet<u32>,
    /// Whether nobody sees the hooks that have nothing on them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hides_hooks: bool,
}

impl OwnedHouse {
    pub fn rent(&self) -> Rent {
        Rent {
            house: self.house,
            owner: self.owner,
            since: self.rent_since,
            paid: self.rent_paid,
        }
    }
}

/// How much of a house's rent is paid. A change in the store only happens if this is
/// still right, so nobody pays the same rent twice, and nobody loses a house that was
/// just paid for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rent {
    pub house: u32,
    pub owner: u32,
    /// When the current period started, in seconds.
    pub since: u32,
    /// How many of the only item that it takes.
    pub paid: u32,
}

/// A planned payment, for `Store::pay_rent`.
#[derive(Clone, Debug, PartialEq)]
pub struct RentPayment {
    /// Before it.
    pub rent: Rent,
    /// `Rent::paid` after it.
    pub paid: u32,
    /// What the payer pays.
    pub deal: Deal,
}

/// A planned purchase, for `Store::buy_house`.
#[derive(Clone, Debug, PartialEq)]
pub struct Purchase {
    pub house: u32,
    /// The time, in seconds.
    pub now: u32,
    /// What the buyer pays.
    pub deal: Deal,
    /// The chest and the hooks of the house. What the last owner left there is gone then.
    pub storage: Vec<u32>,
}

fn tables(prefix: Option<&str>) -> [String; 4] {
    [
        "owned_houses",
        "house_purchases",
        "characters",
        "lost_houses",
    ]
    .map(|name| table_name(prefix, name))
}

/// `Access::default` as JSON.
const NOBODY: &str = r#"{"is_open":false,"guests":{}}"#;

/// `mark` is only set while `buy` or `pay` runs. `house_purchases` has when each account
/// last bought a house, also if it doesn't have it anymore. `lost_houses` has the
/// characters who lost theirs and don't know yet.
pub(crate) fn schema(prefix: Option<&str>) -> String {
    let [owned, purchases, _, lost] = tables(prefix);
    format!(
        "CREATE TABLE IF NOT EXISTS {owned} (house INTEGER PRIMARY KEY, owner INTEGER NOT NULL UNIQUE, bought_at INTEGER NOT NULL, rent_since INTEGER NOT NULL, rent_paid INTEGER NOT NULL DEFAULT 0, access TEXT NOT NULL DEFAULT '{NOBODY}', mark INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS {purchases} (account TEXT PRIMARY KEY, bought_at INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS {lost} (owner INTEGER PRIMARY KEY);"
    )
}

/// Selects the fields of `OwnedHouse`, in their order.
pub fn list(prefix: Option<&str>) -> String {
    let [owned, _, characters, _] = tables(prefix);
    format!(
        "SELECT o.house, o.owner, c.name AS owner_name, c.account, o.bought_at, o.rent_since, o.rent_paid, o.access FROM {owned} o JOIN {characters} c ON c.id = o.owner ORDER BY o.house"
    )
}

/// Selects `bought_at`. Parameter: the account.
pub fn last_purchase(prefix: Option<&str>) -> String {
    let [_, purchases, ..] = tables(prefix);
    format!("SELECT bought_at FROM {purchases} WHERE account = ?1")
}

/// Removes the house of a character, and returns its `house`. Parameter: the character.
pub fn abandon(prefix: Option<&str>) -> String {
    let [owned, ..] = tables(prefix);
    format!("DELETE FROM {owned} WHERE owner = ?1 RETURNING house")
}

/// Changes who can go into a house, unless its owner or that changed since it was read.
/// Returns a row if it did. Parameters: the house, the owner, and `Access` before and after
/// it as JSON.
pub fn set_access(prefix: Option<&str>) -> String {
    let [owned, ..] = tables(prefix);
    format!(
        "UPDATE {owned} SET access = ?4 WHERE house = ?1 AND owner = ?2 AND access = ?3 RETURNING house"
    )
}

/// Statements that have to run in one transaction, in this order. The first gives the
/// buyer the house, with a mark, if everything allows it. The others only do something
/// if there's a mark: changing the items, which returns a `MovedRow` for each, removing
/// what's gone, emptying the chest and the hooks, noting when the account bought it, and removing the
/// mark.
///
/// Those are emptied here and not when someone loses the house, as there are several
/// ways to do that, and nobody can open them in between.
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
/// 6. The house.
///
/// `storage` is `Purchase::storage`.
pub fn buy(prefix: Option<&str>, storage: &[u32]) -> [String; 6] {
    let [owned, purchases, characters, _] = tables(prefix);
    let had_all = has_all(prefix, "?4", "?5");
    let items = table_name(prefix, "items");
    let storage: Vec<_> = storage.iter().map(u32::to_string).collect();
    let storage = storage.join(", ");
    let account = format!("(SELECT account FROM {characters} WHERE id = ?1)");
    [
        format!(
            "INSERT INTO {owned} (house, owner, bought_at, rent_since, mark) SELECT ?2, ?1, ?3, ?3, 1 WHERE {account} IS NOT NULL AND NOT EXISTS (SELECT 1 FROM {owned} WHERE house = ?2) AND NOT EXISTS (SELECT 1 FROM {owned} o JOIN {characters} c ON c.id = o.owner WHERE c.account = {account}) AND NOT EXISTS (SELECT 1 FROM {purchases} WHERE account = {account} AND bought_at + {WAIT} > ?3) AND {had_all} RETURNING house"
        ),
        change_marked(prefix),
        remove_gone(prefix),
        format!(
            "DELETE FROM {items} WHERE owner IN ({storage}) AND EXISTS (SELECT 1 FROM {owned} WHERE house = ?1 AND mark = 1)"
        ),
        format!(
            "INSERT INTO {purchases} (account, bought_at) SELECT c.account, o.bought_at FROM {owned} o JOIN {characters} c ON c.id = o.owner WHERE o.house = ?1 AND o.mark = 1 ON CONFLICT (account) DO UPDATE SET bought_at = excluded.bought_at"
        ),
        unmark(prefix),
    ]
}

/// Changes the items that pay for a house with a mark.
fn change_marked(prefix: Option<&str>) -> String {
    let [owned, ..] = tables(prefix);
    change_items(
        prefix,
        ["?2", "?3", "?4"],
        &format!("EXISTS (SELECT 1 FROM {owned} WHERE house = ?1 AND mark = 1)"),
    )
}

fn unmark(prefix: Option<&str>) -> String {
    let [owned, ..] = tables(prefix);
    format!("UPDATE {owned} SET mark = 0 WHERE house = ?1 AND mark = 1")
}

/// Whether nothing about the rent changed. Its parameters are the fields of `Rent`, in
/// their order.
const IS_CURRENT: &str = "house = ?1 AND owner = ?2 AND rent_since = ?3 AND rent_paid = ?4";

/// Statements that pay rent, in one transaction, in this order. They work like those of
/// `buy`.
///
/// Parameters:
///
/// 1. The fields of `Rent`, what's paid after it, and the first two of
///    `item_parameters`. Returns a row if it did something.
/// 2. The house, and all three of `item_parameters`.
/// 3. None.
/// 4. The house.
pub fn pay(prefix: Option<&str>) -> [String; 4] {
    let [owned, ..] = tables(prefix);
    let had_all = has_all(prefix, "?6", "?7");
    [
        format!(
            "UPDATE {owned} SET rent_paid = ?5, mark = 1 WHERE {IS_CURRENT} AND {had_all} RETURNING house"
        ),
        change_marked(prefix),
        remove_gone(prefix),
        unmark(prefix),
    ]
}

/// Starts the next period, in which nothing is paid yet. Returns a row if it did.
/// Parameters: the fields of `Rent`, and when the next period starts.
pub fn collect(prefix: Option<&str>) -> String {
    let [owned, ..] = tables(prefix);
    format!("UPDATE {owned} SET rent_since = ?5, rent_paid = 0 WHERE {IS_CURRENT} RETURNING house")
}

/// Statements that take a house away, in one transaction, in this order. The first notes
/// that the owner has to be told.
///
/// Parameters: the fields of `Rent`, for both. The second returns a row if it did
/// something.
pub fn lose(prefix: Option<&str>) -> [String; 2] {
    let [owned, _, _, lost] = tables(prefix);
    [
        format!(
            "INSERT OR IGNORE INTO {lost} (owner) SELECT owner FROM {owned} WHERE {IS_CURRENT}"
        ),
        format!("DELETE FROM {owned} WHERE {IS_CURRENT} RETURNING house"),
    ]
}

/// Removes the note of `lose`, and returns its `owner`. Parameter: the character.
pub fn forget_loss(prefix: Option<&str>) -> String {
    let [_, _, _, lost] = tables(prefix);
    format!("DELETE FROM {lost} WHERE owner = ?1 RETURNING owner")
}

/// The parameters about items: see `buy` and `pay`.
pub fn item_parameters(payer: u32, deal: &Deal) -> [String; 3] {
    move_parameters(payer, deal.change())
}

/// Whether `buy` or `pay` did it, from whether its first statement returned a row, and
/// what the second did.
pub fn paid(deal: &Deal, is_marked: bool, rows: &[MovedRow]) -> Result<bool, StoreError> {
    if !is_marked && rows.is_empty() {
        return Ok(false);
    }
    let paid: Option<Moved> = items::moved(deal.change(), rows)?;
    if paid.is_some() != is_marked {
        return Err(StoreError::new("a house was only paid in part"));
    }
    Ok(is_marked)
}
