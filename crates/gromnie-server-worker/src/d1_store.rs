//! Cloudflare D1 storage adapter for gromnie-server.
//!
//! Same three databases (auth/shard/world) as the local SQLite adapter,
//! backed by three D1 database bindings named `AUTH`, `SHARD` and `WORLD`.
//! Migrations run per `connect()` event (cheap; a few statements).
//!
//! `worker/src/lib.rs` falls back to `MemoryStore` when the bindings are not
//! configured, so the worker keeps working with zero D1 setup.

use std::future::Future;
use std::pin::Pin;

use gromnie_server_core::appearance::CharacterSetup;
use gromnie_server_core::contracts::{self, ContractRecord, Tracked, TrackedRow};
use gromnie_server_core::corpses::{self, CorpseRecord};
use gromnie_server_core::experience::{CharacterStats, VITALS_COUNT};
use gromnie_server_core::fixtures::{self, FixtureRecord};
use gromnie_server_core::hand_ins::{self, HandIn};
use gromnie_server_core::items::Position;
use gromnie_server_core::items::books::{self, Page, PageChange};
use gromnie_server_core::items::deals::Deal;
use gromnie_server_core::items::inscriptions::{self, Inscription};
use gromnie_server_core::items::placements::{self, PlacementRecord};
use gromnie_server_core::items::store::{self as item_store, ContainedItem, Moved, MovedRow};
use gromnie_server_core::items::{Definition, GroundRow, ItemRecord, Move, NewItem, definitions};
use gromnie_server_core::links;
use gromnie_server_core::looks::clothing::ClothingTables;
use gromnie_server_core::looks::store as look_store;
use gromnie_server_core::looks::tables::LookTable;
use gromnie_server_core::moderation::store::{self as moderation_store, Statement, Value};
use gromnie_server_core::moderation::{Record, Report, Role, Sanction, Sanctions};
use gromnie_server_core::monsters::{self, MonsterRecord};
use gromnie_server_core::npcs::{self, NpcRecord};
use gromnie_server_core::ownership::{self, Access, OwnedHouse, Purchase, Rent, RentPayment};
use gromnie_server_core::portals::{self, PortalRecord};
use gromnie_server_core::recipes::{self, RecipeRecord};
use gromnie_server_core::rooms::Rooms;
use gromnie_server_core::rooms::store as room_store;
use gromnie_server_core::shard_sql;
use gromnie_server_core::spells::{self, SpellRecord};
use gromnie_server_core::stamps::{self, Stamp, StampChange};
use gromnie_server_core::store::{
    AccountRecord, AddCharacter, AddFriend, CharacterKey, CharacterRecord, Charter, Charters,
    FriendRecord, MemberRecord, MemberRow, OLD_ACCOUNTS, Oath, PassedUp, Played, Store, StoreError,
    WorldInfo, auth_schema, old_accounts_sql, save_played_sql, save_vitals_sql, shard_schema,
    vitals_text, world_schema,
};
use gromnie_server_core::ties::Ties;
use gromnie_server_core::treasure::{self, DetailsRecord};
use worker::{
    Env,
    d1::{D1Database, D1PreparedStatement, D1Result},
    send::SendFuture,
    wasm_bindgen::JsValue,
};

use crate::schema::statements;

/// Expected binding names in `wrangler.toml` (`[[d1_databases]]`).
pub const BINDING_AUTH: &str = "AUTH";
pub const BINDING_SHARD: &str = "SHARD";
pub const BINDING_WORLD: &str = "WORLD";

#[derive(serde::Deserialize)]
struct Row {
    name: String,
    password_hash: String,
    created_at: f64,
}

#[derive(serde::Deserialize)]
struct PlayedRow {
    seconds: u32,
    place: Option<String>,
    vitals: Option<String>,
    lifestone: Option<String>,
    ties: Option<String>,
}

#[derive(serde::Deserialize)]
struct CharacterRow {
    id: i64,
    account: String,
    name: String,
    created_at: f64,
    setup_id: u32,
    heritage_group: u32,
    gender: u32,
    delete_at: Option<f64>,
}

impl From<CharacterRow> for CharacterRecord {
    fn from(row: CharacterRow) -> Self {
        Self {
            id: row.id as u32,
            account: row.account,
            name: row.name,
            created_at: row.created_at,
            setup_id: row.setup_id,
            heritage_group: row.heritage_group,
            gender: row.gender,
            delete_at: row.delete_at,
        }
    }
}

#[derive(serde::Deserialize)]
struct RoomsRow {
    rooms: String,
}

#[derive(serde::Deserialize)]
struct ClothingRow {
    id: u32,
    clothing: String,
}

#[derive(serde::Deserialize)]
struct IdRow {
    id: u32,
}

#[derive(serde::Deserialize)]
struct CharterRow {
    monarch_id: u32,
    charter: String,
}

#[derive(serde::Deserialize)]
struct HouseRow {
    house: u32,
    owner: u32,
    owner_name: String,
    account: String,
    bought_at: u32,
    rent_since: u32,
    rent_paid: u32,
    /// JSON
    access: String,
}

#[derive(serde::Deserialize)]
struct WorldRow {
    key: String,
    value: String,
}

#[derive(serde::Deserialize)]
struct StatsRow {
    stats: String,
}

#[derive(serde::Deserialize)]
struct FriendRow {
    friend_id: u32,
    name: String,
}

#[derive(serde::Deserialize)]
struct ItemRow {
    id: u32,
    class: u32,
    amount: u32,
    container: u32,
    place: u32,
    uses: Option<u16>,
    own_values: Option<String>,
}

/// A row of `list_items_of`.
#[derive(serde::Deserialize)]
struct OwnedItemRow {
    owner: u32,
    #[serde(flatten)]
    item: ItemRow,
}

impl From<ItemRow> for ItemRecord {
    fn from(row: ItemRow) -> Self {
        Self {
            id: row.id,
            class: row.class,
            amount: row.amount,
            container: row.container,
            place: row.place,
            uses: row.uses,
            own: row.own_values.map(Into::into),
        }
    }
}

#[derive(serde::Deserialize)]
struct ContractRow {
    contract: String,
}

#[derive(serde::Deserialize)]
struct RecipeRow {
    recipe: String,
}

#[derive(serde::Deserialize)]
struct SpellRow {
    spell: String,
}

#[derive(serde::Deserialize)]
struct NpcRow {
    npc: String,
}

#[derive(serde::Deserialize)]
struct MonsterRow {
    monster: String,
}

#[derive(serde::Deserialize)]
struct DetailsRow {
    details: String,
}

#[derive(serde::Deserialize)]
struct PlacementRow {
    placement: String,
}

#[derive(serde::Deserialize)]
struct FixtureRow {
    fixture: String,
}

#[derive(serde::Deserialize)]
struct PortalRow {
    portal: String,
}

#[derive(serde::Deserialize)]
struct DefinitionRow {
    definition: String,
}

#[derive(serde::Deserialize)]
struct PageRow {
    page: String,
}

#[derive(serde::Deserialize)]
struct RoleRow {
    role: String,
}

#[derive(serde::Deserialize)]
struct SanctionRow {
    kind: String,
    until: Option<f64>,
    reason: String,
}

#[derive(serde::Deserialize)]
struct ReportRow {
    at: f64,
    account: String,
    character: String,
    reported_account: Option<String>,
    reported: String,
    complaint: String,
}

/// Three D1 databases (auth, shard, world) on the same account.
pub struct D1Store {
    auth: D1Database,
    shard: D1Database,
    world: D1Database,
}

fn err<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::new(e.to_string())
}

fn parameter(value: Value) -> JsValue {
    match value {
        Value::Null => JsValue::NULL,
        Value::Number(number) => JsValue::from_f64(number),
        Value::Text(text) => JsValue::from_str(text),
    }
}

/// Run a query that takes a number and selects pages.
async fn list_pages(database: &D1Database, sql: String, of: u32) -> Result<Vec<Page>, StoreError> {
    let stmt = database.prepare(sql).bind(&[JsValue::from_f64(of.into())]);
    let stmt = stmt.map_err(err)?;
    let result = SendFuture::new(stmt.all()).await.map_err(err)?;
    let rows: Vec<PageRow> = result.results().map_err(err)?;
    rows.iter()
        .map(|row| serde_json::from_str(&row.page).map_err(err))
        .collect()
}

/// Run a query that selects `count`.
async fn count(database: &D1Database, sql: String) -> Result<u32, StoreError> {
    let found: Option<u32> = SendFuture::new(database.prepare(sql).first(Some("count")))
        .await
        .map_err(err)?;
    found.ok_or_else(|| StoreError::new("a count returned nothing"))
}

/// Apply a schema completely or not at all: D1 runs a batch as one transaction. It also
/// counts as one query, of which there's a limit per invocation.
async fn apply(database: &D1Database, schema: &str) -> Result<(), StoreError> {
    let statements = statements(schema).into_iter();
    let batch = statements.map(|sql| database.prepare(sql)).collect();
    let results = SendFuture::new(database.batch(batch)).await.map_err(err)?;
    match results.iter().find(|result| !result.success()) {
        None => Ok(()),
        Some(failed) => Err(StoreError::new(
            failed
                .error()
                .unwrap_or_else(|| "the batch failed".to_string()),
        )),
    }
}

impl D1Store {
    /// Build a store from the bindings on `env`; `None` if any binding is
    /// missing (callers fall back to in-memory storage in that case).
    pub fn from_env(env: &Env) -> Option<Self> {
        let auth = env.d1(BINDING_AUTH).ok()?;
        let shard = env.d1(BINDING_SHARD).ok()?;
        let world = env.d1(BINDING_WORLD).ok()?;
        Some(Self { auth, shard, world })
    }

    /// Apply the canonical schemas to all three databases (idempotent). Fails
    /// before it changes anything if the accounts are from a version that didn't
    /// hash passwords. Also fails if the characters or items are from an older
    /// version.
    pub async fn migrate(&self) -> Result<(), StoreError> {
        let old_accounts = self.auth.prepare(old_accounts_sql(None));
        let old_accounts: Option<String> = SendFuture::new(old_accounts.first(Some("name")))
            .await
            .map_err(err)?;
        if old_accounts.is_some() {
            return Err(StoreError::new(OLD_ACCOUNTS));
        }
        let old = count(&self.world, definitions::count_old_tables(None)).await?;
        definitions::check_old_tables(old)?;
        apply(&self.auth, &auth_schema(None)).await?;
        apply(&self.shard, &shard_schema(None)).await?;
        apply(&self.world, &world_schema(None)).await?;
        shard_sql::check_ids(count(&self.shard, shard_sql::count_wrong_ids(None)).await?)?;
        item_store::check_tables(count(&self.shard, item_store::count_tables(None)).await?)
    }

    /// Run a statement on the shard database for its effect.
    async fn run_on_shard(&self, sql: &str, values: &[JsValue]) -> Result<(), StoreError> {
        let stmt = self.shard.prepare(sql).bind(values).map_err(err)?;
        let result = SendFuture::new(stmt.run()).await.map_err(err)?;
        if result.success() {
            return Ok(());
        }
        let error = result.error();
        Err(StoreError::new(
            error.unwrap_or_else(|| "a statement failed".to_string()),
        ))
    }

    /// Run all of `statements` in the auth database, or none.
    /// Returns whether the first statement changed something.
    async fn run(&self, statements: Vec<Statement<'_>>) -> Result<bool, StoreError> {
        let mut batch = Vec::new();
        for (sql, values) in statements {
            let values: Vec<JsValue> = values.into_iter().map(parameter).collect();
            batch.push(self.auth.prepare(sql).bind(&values).map_err(err)?);
        }
        let results = SendFuture::new(self.auth.batch(batch)).await.map_err(err)?;
        for result in &results {
            if !result.success() {
                let error = result.error();
                return Err(StoreError::new(
                    error.unwrap_or_else(|| "the batch failed".to_string()),
                ));
            }
        }
        let first = results
            .first()
            .ok_or_else(|| StoreError::new("a batch returned nothing"))?;
        let changes = first.meta().map_err(err)?.and_then(|meta| meta.changes);
        let changes = changes.ok_or_else(|| StoreError::new("D1 didn't count the changes"))?;
        Ok(changes > 0)
    }

    /// Run a statement that returns the ID of the character it changed, if any.
    /// Returns whether it did.
    async fn change_character(&self, sql: String, params: &[JsValue]) -> Result<bool, StoreError> {
        let stmt = self.shard.prepare(sql).bind(params).map_err(err)?;
        let id: Option<u32> = SendFuture::new(stmt.first(Some("id"))).await.map_err(err)?;
        Ok(id.is_some())
    }

    /// Run statements completely or not at all: D1 runs a batch as one
    /// transaction. Returns the IDs that the first one does.
    async fn change_all(
        &self,
        statements: Vec<D1PreparedStatement>,
    ) -> Result<Vec<u32>, StoreError> {
        let rows: Vec<IdRow> = self.change_rows(statements).await?;
        Ok(rows.into_iter().map(|row| row.id).collect())
    }

    /// The same, but returns all of what the first one does.
    async fn change_rows<T: serde::de::DeserializeOwned>(
        &self,
        statements: Vec<D1PreparedStatement>,
    ) -> Result<Vec<T>, StoreError> {
        let results = self.run_batch(statements).await?;
        let first = results
            .first()
            .ok_or_else(|| StoreError::new("a batch returned nothing"))?;
        first.results().map_err(err)
    }

    /// Run statements on the shard database, all or none of them.
    async fn run_batch(
        &self,
        statements: Vec<D1PreparedStatement>,
    ) -> Result<Vec<D1Result>, StoreError> {
        let results = SendFuture::new(self.shard.batch(statements)).await;
        let results = results.map_err(err)?;
        for result in &results {
            if !result.success() {
                let error = result.error();
                return Err(StoreError::new(
                    error.unwrap_or_else(|| "a batch failed".to_string()),
                ));
            }
        }
        Ok(results)
    }

    /// Change what a character has, completely or not at all.
    async fn change_items(
        &self,
        character_id: u32,
        planned: &Move,
    ) -> Result<Option<Moved>, StoreError> {
        if let Some(stamp) = planned.stamp() {
            return self
                .change_items_with_stamp(character_id, planned, stamp)
                .await;
        }
        let statements = {
            let params = item_store::move_parameters(character_id, planned);
            let params: [JsValue; 3] = params.map(Into::into);
            let [change, clean_up] = item_store::move_items(None);
            let change = self.shard.prepare(change).bind(&params).map_err(err)?;
            vec![change, self.shard.prepare(clean_up)]
        };
        let rows: Vec<MovedRow> = self.change_rows(statements).await?;
        item_store::moved(planned, &rows)
    }

    /// The same, for a character who has these vitals after it.
    async fn change_items_and_vitals(
        &self,
        character_id: u32,
        planned: &Move,
        vitals: [u32; VITALS_COUNT],
    ) -> Result<Option<Moved>, StoreError> {
        let statements = {
            let params = item_store::move_parameters(character_id, planned);
            let [owners, before, changed] = params.map(JsValue::from);
            let [change, clean_up] = item_store::move_items(None);
            let bind = |sql, params: &[JsValue]| self.shard.prepare(sql).bind(params).map_err(err);
            vec![
                bind(
                    save_vitals_sql(None),
                    &[
                        character_id.into(),
                        vitals_text(vitals).into(),
                        owners.clone(),
                        before.clone(),
                    ],
                )?,
                bind(change, &[owners, before, changed])?,
                self.shard.prepare(clean_up),
            ]
        };
        let results = self.run_batch(statements).await?;
        let [_, moved, _] = &results[..] else {
            return Err(StoreError::new("a batch returned nothing"));
        };
        let rows: Vec<MovedRow> = moved.results().map_err(err)?;
        item_store::moved(planned, &rows)
    }

    /// The same, for a move that comes with a stamp.
    async fn change_items_with_stamp(
        &self,
        character_id: u32,
        planned: &Move,
        stamp: &StampChange,
    ) -> Result<Option<Moved>, StoreError> {
        let statements = {
            let items = item_store::move_parameters(character_id, planned);
            let [owners, before, changed] = items.map(JsValue::from);
            let new = stamp.given()?;
            let key = [
                character_id.into(),
                stamp.quest.as_str().into(),
                new.times.into(),
                new.stamped_at.into(),
            ];
            let old = match stamp.before {
                Some(old) => [old.times.into(), old.stamped_at.into()],
                None => [JsValue::NULL, JsValue::NULL],
            };
            let [record, change, clean_up] = stamps::move_items(None);
            let bind = |sql, rest: &[JsValue]| {
                let params = [&key[..], rest].concat();
                self.shard.prepare(sql).bind(&params).map_err(err)
            };
            let [old_times, old_time] = old;
            vec![
                bind(
                    record,
                    &[old_times, old_time, owners.clone(), before.clone()],
                )?,
                bind(change, &[owners, before, changed])?,
                self.shard.prepare(clean_up),
            ]
        };
        let results = self.run_batch(statements).await?;
        let [_, moved, _] = &results[..] else {
            return Err(StoreError::new("a batch returned nothing"));
        };
        let rows: Vec<MovedRow> = moved.results().map_err(err)?;
        item_store::moved(planned, &rows)
    }

    async fn stored_stats(&self, character_id: u32) -> Result<Option<StatsRow>, StoreError> {
        let stmt = self
            .shard
            .prepare("SELECT stats FROM character_stats WHERE character_id = ?")
            .bind(&[JsValue::from_f64(character_id.into())])
            .map_err(err)?;
        SendFuture::new(stmt.first(None)).await.map_err(err)
    }

    /// Hand in an item, completely or not at all.
    async fn finish_hand_in(
        &self,
        character_id: u32,
        hand_in: &HandIn,
    ) -> Result<Option<Moved>, StoreError> {
        let Some(old) = self.stored_stats(character_id).await? else {
            return Ok(None);
        };
        // As in `replace_stats`
        let parsed: CharacterStats = serde_json::from_str(&old.stats).map_err(err)?;
        if parsed != hand_in.old_stats {
            return Ok(None);
        }
        let statements = {
            let new = serde_json::to_string(&hand_in.stats).map_err(err)?;
            let stats = [old.stats, hand_ins::marked(&new), new];
            let [old, marked, new] = stats.map(JsValue::from);
            let items = hand_ins::item_parameters(character_id, hand_in);
            let [owners, before, changed] = items.map(JsValue::from);
            let id = JsValue::from_f64(character_id.into());
            let stamps = hand_in.stamps();
            let quests =
                stamps.map(|it| it.map_or(JsValue::NULL, |stamp| stamp.quest.as_str().into()));
            let numbers = |stamp: Option<Stamp>| match stamp {
                Some(stamp) => [stamp.times.into(), stamp.stamped_at.into()],
                None => [JsValue::NULL, JsValue::NULL],
            };
            let old_stamps = stamps.map(|it| numbers(it.and_then(|stamp| stamp.before)));
            let new_stamps = hand_in.new_stamps();
            let text = |quest: Option<&str>| quest.map_or(JsValue::NULL, JsValue::from);
            let [quest, second_quest] = &quests;
            let [[old_times, old_time], [second_times, second_time]] = &old_stamps;
            let [mark, record, erase, give, change, clean_up, unmark] = hand_ins::hand_in(None);
            let bind = |sql, params: &[&JsValue]| {
                let params: Vec<_> = params.iter().copied().cloned().collect();
                self.shard.prepare(sql).bind(&params).map_err(err)
            };
            let contract = hand_in.contract;
            let contract = contract.map_or(JsValue::NULL, JsValue::from);
            let record_stamp = |index: usize| {
                let new = new_stamps[index];
                let [times, time] = numbers(new.map(|(_, stamp)| stamp));
                let quest = text(new.map(|(quest, _)| quest));
                bind(record.clone(), &[&id, &marked, &quest, &times, &time])
            };
            let [erased, also_erased] = hand_in.erased().map(text);
            vec![
                bind(
                    mark,
                    &[
                        &id,
                        &old,
                        &marked,
                        &owners,
                        &before,
                        quest,
                        old_times,
                        old_time,
                        second_quest,
                        second_times,
                        second_time,
                    ],
                )?,
                record_stamp(0)?,
                record_stamp(1)?,
                bind(erase, &[&id, &marked, &erased, &also_erased])?,
                bind(give, &[&id, &marked, &contract])?,
                bind(change, &[&id, &marked, &owners, &before, &changed])?,
                self.shard.prepare(clean_up),
                bind(unmark, &[&id, &marked, &new])?,
            ]
        };
        let results = self.run_batch(statements).await?;
        let [marked, _, _, _, _, moved, ..] = &results[..] else {
            return Err(StoreError::new("a batch returned nothing"));
        };
        let marked: Vec<serde_json::Value> = marked.results().map_err(err)?;
        let moved: Vec<MovedRow> = moved.results().map_err(err)?;
        hand_ins::handed_in(hand_in, !marked.is_empty(), &moved)
    }

    /// Pay for a house or its rent, completely or not at all. `claim` marks the house,
    /// and has its own parameters before those about items. `after` are the statements
    /// that take its number, after the items changed.
    async fn pay_for_house(
        &self,
        payer: u32,
        house: u32,
        deal: &Deal,
        claim: (String, &[u32]),
        [pay, clean_up]: [String; 2],
        after: Vec<String>,
    ) -> Result<bool, StoreError> {
        let statements = {
            let items = ownership::item_parameters(payer, deal);
            let [owners, before, changed] = items.map(JsValue::from);
            let number = |it: u32| JsValue::from_f64(it.into());
            let bind = |sql, params: &[JsValue]| self.shard.prepare(sql).bind(params).map_err(err);
            let mut params: Vec<_> = claim.1.iter().map(|it| number(*it)).collect();
            params.extend([owners.clone(), before.clone()]);
            let mut statements = vec![
                bind(claim.0, &params)?,
                bind(pay, &[number(house), owners, before, changed])?,
                self.shard.prepare(clean_up),
            ];
            for sql in after {
                statements.push(bind(sql, &[number(house)])?);
            }
            statements
        };
        let results = self.run_batch(statements).await?;
        let [claimed, paid, ..] = &results[..] else {
            return Err(StoreError::new("a batch returned nothing"));
        };
        let claimed: Vec<serde_json::Value> = claimed.results().map_err(err)?;
        let paid: Vec<MovedRow> = paid.results().map_err(err)?;
        ownership::paid(deal, !claimed.is_empty(), &paid)
    }

    async fn finish_purchase(&self, buyer: u32, purchase: &Purchase) -> Result<bool, StoreError> {
        let Purchase {
            house,
            now,
            deal,
            storage,
        } = purchase;
        let [claim, pay, clean_up, empty, note, unmark] = ownership::buy(None, storage);
        let claim = (claim, &[buyer, *house, *now][..]);
        let after = vec![empty, note, unmark];
        self.pay_for_house(buyer, *house, deal, claim, [pay, clean_up], after)
            .await
    }

    async fn finish_rent(&self, payer: u32, payment: &RentPayment) -> Result<bool, StoreError> {
        let RentPayment { rent, paid, deal } = payment;
        let [claim, pay, clean_up, unmark] = ownership::pay(None);
        let numbers = [rent.house, rent.owner, rent.since, rent.paid, *paid];
        let claim = (claim, &numbers[..]);
        self.pay_for_house(
            payer,
            rent.house,
            deal,
            claim,
            [pay, clean_up],
            vec![unmark],
        )
        .await
    }

    async fn take_house(&self, rent: &Rent) -> Result<bool, StoreError> {
        let statements = {
            let numbers = [rent.house, rent.owner, rent.since, rent.paid];
            let params = numbers.map(|it| JsValue::from_f64(it.into()));
            let statements = ownership::lose(None).map(|sql| self.shard.prepare(sql).bind(&params));
            let statements = statements.into_iter().collect::<Result<Vec<_>, _>>();
            statements.map_err(err)?
        };
        let results = self.run_batch(statements).await?;
        let [_, lost] = &results[..] else {
            return Err(StoreError::new("a batch returned nothing"));
        };
        let lost: Vec<serde_json::Value> = lost.results().map_err(err)?;
        Ok(!lost.is_empty())
    }
}

impl Store for D1Store {
    fn get_account<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<AccountRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .auth
                .prepare("SELECT name, password_hash, created_at FROM accounts WHERE name = ?")
                .bind(&[JsValue::from_str(name)])
                .map_err(err)?;
            let row: Option<Row> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            Ok(row.map(|r| AccountRecord {
                name: r.name,
                password_hash: r.password_hash,
                created_at: r.created_at,
            }))
        })
    }

    fn create_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .auth
                .prepare(
                    "INSERT OR IGNORE INTO accounts (name, password_hash, created_at) VALUES (?, ?, ?) RETURNING name",
                )
                .bind(&[
                    JsValue::from_str(name),
                    JsValue::from_str(password_hash),
                    JsValue::from_f64(created_at),
                ])
                .map_err(err)?;
            let added: Option<String> = SendFuture::new(stmt.first(Some("name")))
                .await
                .map_err(err)?;
            Ok(added.is_some())
        })
    }

    fn create_linked_account<'a>(
        &'a self,
        name: &'a str,
        password_hash: &'a str,
        created_at: f64,
        did: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let statements = links::create_account(None, name, password_hash, created_at, did);
            SendFuture::new(self.run(statements)).await
        })
    }

    fn get_did<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self.auth.prepare(links::get_did(None));
            let stmt = stmt.bind(&[JsValue::from_str(account)]).map_err(err)?;
            SendFuture::new(stmt.first(Some("did"))).await.map_err(err)
        })
    }

    fn use_ticket<'a>(
        &'a self,
        id: &'a str,
        expires: f64,
        forget: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let old = self
                .auth
                .prepare("DELETE FROM used_tickets WHERE expires <= ?")
                .bind(&[JsValue::from_f64(forget)])
                .map_err(err)?;
            SendFuture::new(old.run()).await.map_err(err)?;
            let stmt = self
                .auth
                .prepare(
                    "INSERT OR IGNORE INTO used_tickets (id, expires) VALUES (?, ?) RETURNING id",
                )
                .bind(&[JsValue::from_str(id), JsValue::from_f64(expires)])
                .map_err(err)?;
            let added: Option<String> =
                SendFuture::new(stmt.first(Some("id"))).await.map_err(err)?;
            Ok(added.is_some())
        })
    }

    fn create_character<'a>(
        &'a self,
        account: &'a str,
        name: &'a str,
        setup: CharacterSetup,
        created_at: f64,
        stats: Option<&'a CharacterStats>,
        items: &'a [NewItem],
    ) -> Pin<Box<dyn Future<Output = Result<AddCharacter, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            // Account must exist (the core creates it before adding characters).
            let exists = SendFuture::new(self.get_account(account)).await?.is_some();
            if !exists {
                return Ok(AddCharacter::NoAccount);
            }

            // One statement checks everything, which makes this atomic.
            let stmt = self
                .shard
                .prepare(shard_sql::add_character(None))
                .bind(&[
                    JsValue::from_str(account),
                    JsValue::from_str(name),
                    JsValue::from_f64(created_at),
                    JsValue::from_f64(setup.setup_id as f64),
                    JsValue::from_f64(setup.heritage_group as f64),
                    JsValue::from_f64(setup.gender as f64),
                ])
                .map_err(err)?;
            let mut statements = vec![stmt];
            if let Some(stats) = stats {
                // `changes()` is 0 if the character wasn't added.
                let json = serde_json::to_string(stats).map_err(err)?;
                let stmt = self
                    .shard
                    .prepare(
                        "INSERT OR REPLACE INTO character_stats (character_id, stats) SELECT last_insert_rowid(), ?1 WHERE changes() = 1",
                    )
                    .bind(&[JsValue::from_str(&json)])
                    .map_err(err)?;
                statements.push(stmt);
            }
            if !items.is_empty() {
                // Again, this is 0 if the character wasn't added: the statement
                // before either adds one row or none.
                let sql = item_store::add_starting_items(None) + " AND changes() = 1";
                let stmt = self
                    .shard
                    .prepare(sql)
                    .bind(&[
                        JsValue::from_str(account),
                        JsValue::from_str(name),
                        JsValue::from_str(&item_store::new_items(items)),
                    ])
                    .map_err(err)?;
                statements.push(stmt);
            }
            // A batch is a transaction.
            let results = SendFuture::new(self.shard.batch(statements))
                .await
                .map_err(err)?;
            for result in &results {
                if !result.success() {
                    let message = result.error();
                    return Err(StoreError::new(
                        message.unwrap_or_else(|| "create_character failed".to_string()),
                    ));
                }
            }
            let added = results.first().map(|result| result.results::<IdRow>());
            let added = added.transpose().map_err(err)?.unwrap_or_default();
            if let Some(row) = added.first() {
                return Ok(AddCharacter::Added(row.id));
            }
            let stmt = self
                .shard
                .prepare(shard_sql::why_not_added(None))
                .bind(&[JsValue::from_str(account), JsValue::from_str(name)])
                .map_err(err)?;
            let reason: Option<String> = SendFuture::new(stmt.first(Some("reason")))
                .await
                .map_err(err)?;
            shard_sql::not_added(&reason.unwrap_or_default())
        })
    }

    fn get_stats<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterStats>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare("SELECT stats FROM character_stats WHERE character_id = ?")
                .bind(&[JsValue::from_f64(character_id as f64)])
                .map_err(err)?;
            let row: Option<StatsRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            let parsed = match row {
                Some(r) => Some(serde_json::from_str(&r.stats).map_err(err)?),
                None => None,
            };
            Ok(parsed)
        })
    }

    fn save_stats<'a>(
        &'a self,
        character_id: u32,
        stats: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let json = serde_json::to_string(stats).map_err(err)?;
            let stmt = self
                .shard
                .prepare(
                    "INSERT OR REPLACE INTO character_stats (character_id, stats) VALUES (?, ?)",
                )
                .bind(&[
                    JsValue::from_f64(character_id as f64),
                    JsValue::from_str(&json),
                ])
                .map_err(err)?;
            let result = SendFuture::new(stmt.run()).await.map_err(err)?;
            if !result.success() {
                return Err(StoreError::new(
                    result
                        .error()
                        .unwrap_or_else(|| "save_stats failed".to_string()),
                ));
            }
            Ok(())
        })
    }

    fn replace_stats<'a>(
        &'a self,
        character_id: u32,
        old: Option<&'a CharacterStats>,
        new: &'a CharacterStats,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let id = JsValue::from_f64(character_id.into());
            let new = JsValue::from_str(&serde_json::to_string(new).map_err(err)?);
            let stored = self.stored_stats(character_id).await?;
            // Older characters were stored without some fields, so this
            // compares what the text means.
            let parsed: Option<CharacterStats> = stored
                .as_ref()
                .map(|row| serde_json::from_str(&row.stats))
                .transpose()
                .map_err(err)?;
            if parsed.as_ref() != old {
                return Ok(false);
            }
            // Someone else can have written since, so this checks again.
            let stmt = match stored {
                Some(row) => self
                    .shard
                    .prepare(
                        "UPDATE character_stats SET stats = ?2 WHERE character_id = ?1 AND stats = ?3 RETURNING character_id AS id",
                    )
                    .bind(&[id, new, JsValue::from_str(&row.stats)]),
                None => self
                    .shard
                    .prepare(
                        "INSERT OR IGNORE INTO character_stats (character_id, stats) VALUES (?1, ?2) RETURNING character_id AS id",
                    )
                    .bind(&[id, new]),
            }
            .map_err(err)?;
            let written: Option<u32> =
                SendFuture::new(stmt.first(Some("id"))).await.map_err(err)?;
            Ok(written.is_some())
        })
    }

    fn list_characters<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CharacterRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare(format!(
                    "{} WHERE c.account = ? ORDER BY c.id",
                    shard_sql::select_characters(None)
                ))
                .bind(&[JsValue::from_str(account)])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<CharacterRow> = result.results().map_err(err)?;
            Ok(rows.into_iter().map(Into::into).collect())
        })
    }

    fn find_character<'a>(
        &'a self,
        key: CharacterKey<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Option<CharacterRecord>, StoreError>> + Send + 'a>>
    {
        Box::pin(async move {
            let (condition, value) = match key {
                CharacterKey::Id(id) => ("c.id = ?", JsValue::from_f64(id.into())),
                CharacterKey::Name(name) => ("c.name = ? COLLATE NOCASE", JsValue::from_str(name)),
            };
            let stmt = self
                .shard
                .prepare(format!(
                    "{} WHERE {condition} ORDER BY c.id LIMIT 1",
                    shard_sql::select_characters(None)
                ))
                .bind(&[value])
                .map_err(err)?;
            let row: Option<CharacterRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            Ok(row.map(Into::into))
        })
    }

    fn save_played(
        &self,
        character_id: u32,
        progress: Played,
    ) -> Pin<Box<dyn Future<Output = Result<Played, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let text = |text: Option<String>| text.map_or(JsValue::NULL, JsValue::from);
            let place = text(progress.place.map(Position::to_text));
            let vitals = text(progress.vitals_text());
            let lifestone = text(progress.lifestone.map(Position::to_text));
            let ties = text(progress.ties.map(Ties::to_text));
            let (id, seconds) = (character_id.into(), progress.seconds.into());
            let stmt = self
                .shard
                .prepare(save_played_sql(None))
                .bind(&[id, seconds, place, vitals, lifestone, ties])
                .map_err(err)?;
            let row: Option<PlayedRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            let row = row.ok_or_else(|| StoreError::new("save_played returned nothing"))?;
            Ok(Played::from_row(
                row.seconds,
                row.place.as_deref(),
                row.vitals.as_deref(),
                row.lifestone.as_deref(),
                row.ties.as_deref(),
            ))
        })
    }

    fn list_items(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ItemRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare(item_store::list_items(None))
                .bind(&[JsValue::from_f64(character_id.into())])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<ItemRow> = result.results().map_err(err)?;
            Ok(rows.into_iter().map(Into::into).collect())
        })
    }

    fn list_items_of<'a>(
        &'a self,
        containers: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContainedItem>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let containers = serde_json::to_string(containers).map_err(err)?;
            let stmt = self
                .shard
                .prepare(item_store::list_items_of(None))
                .bind(&[JsValue::from_str(&containers)])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<OwnedItemRow> = result.results().map_err(err)?;
            let rows = rows.into_iter();
            Ok(rows.map(|row| (row.owner, row.item.into())).collect())
        })
    }

    fn item_definitions<'a>(
        &'a self,
        classes: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Definition>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let classes = serde_json::to_string(classes).map_err(err)?;
            let stmt = self
                .world
                .prepare(definitions::list(None))
                .bind(&[JsValue::from_str(&classes)])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<DefinitionRow> = result.results().map_err(err)?;
            // One that can't be read counts as missing, and must not hide others.
            let found = rows.into_iter();
            Ok(found
                .filter_map(|row| serde_json::from_str(&row.definition).ok())
                .collect())
        })
    }

    fn book_pages(
        &self,
        class: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>> {
        Box::pin(async move { list_pages(&self.world, books::list(None), class).await })
    }

    fn ground_items(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<GroundRow>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(item_store::ground_items(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            result.results().map_err(err)
        })
    }

    fn remove_ground_items<'a>(
        &'a self,
        ids: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let ids = serde_json::to_string(ids).map_err(err)?;
            let sql = item_store::remove_ground_items(None);
            SendFuture::new(self.run_on_shard(&sql, &[ids.into()])).await
        })
    }

    fn inscription(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Inscription>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare(inscriptions::get(None))
                .bind(&[JsValue::from_f64(item.into())])
                .map_err(err)?;
            let found: Option<String> = SendFuture::new(stmt.first(Some("inscription")))
                .await
                .map_err(err)?;
            found
                .map(|inscription| serde_json::from_str(&inscription).map_err(err))
                .transpose()
        })
    }

    fn written_items<'a>(
        &'a self,
        owners: &'a [u32],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let owners = serde_json::to_string(owners).map_err(err)?;
            let stmt = self
                .shard
                .prepare(inscriptions::written_items(None))
                .bind(&[JsValue::from_str(&owners)])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<IdRow> = result.results().map_err(err)?;
            Ok(rows.into_iter().map(|row| row.id).collect())
        })
    }

    fn inscribe<'a>(
        &'a self,
        item: u32,
        inscription: &'a Inscription,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let (sql, values) = inscriptions::set(None, item, inscription);
            let values: Vec<_> = values.into_iter().map(parameter).collect();
            SendFuture::new(self.change_character(sql, &values)).await
        })
    }

    fn item_pages(
        &self,
        item: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Page>, StoreError>> + Send + '_>> {
        Box::pin(async move { list_pages(&self.shard, books::item_pages(None), item).await })
    }

    fn change_page<'a>(
        &'a self,
        owner: u32,
        item: u32,
        page: u32,
        change: PageChange<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let (sql, values) = books::change_page(None, owner, item, page, change);
            let values: Vec<_> = values.into_iter().map(parameter).collect();
            SendFuture::new(self.change_character(sql, &values)).await
        })
    }

    fn move_items<'a>(
        &'a self,
        character_id: u32,
        planned: &'a Move,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move { self.change_items(character_id, planned).await })
    }

    fn make_deal<'a>(
        &'a self,
        character_id: u32,
        deal: &'a Deal,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let Some(vitals) = deal.vitals() else {
                return self.change_items(character_id, deal.change()).await;
            };
            self.change_items_and_vitals(character_id, deal.change(), vitals)
                .await
        })
    }

    fn item_placements(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PlacementRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(placements::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<PlacementRow> = result.results().map_err(err)?;
            Ok(rows
                .iter()
                .filter_map(|row| serde_json::from_str(&row.placement).ok())
                .collect())
        })
    }

    fn stamp<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Stamp>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let key = [character_id.into(), quest.into()];
            let stmt = self.shard.prepare(stamps::find(None));
            let stmt = stmt.bind(&key).map_err(err)?;
            SendFuture::new(stmt.first(None)).await.map_err(err)
        })
    }

    fn count_kill<'a>(
        &'a self,
        character_id: u32,
        quest: &'a str,
        goal: u32,
        begins: bool,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let params = [
                character_id.into(),
                quest.into(),
                goal.into(),
                now.into(),
                u32::from(begins).into(),
            ];
            let stmt = self.shard.prepare(stamps::count_kill(None));
            let stmt = stmt.bind(&params).map_err(err)?;
            SendFuture::new(stmt.first(Some("times")))
                .await
                .map_err(err)
        })
    }

    fn tracked(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Tracked, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(contracts::tracked(None));
            let stmt = stmt.bind(&[character_id.into()]).map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<TrackedRow> = result.results().map_err(err)?;
            Ok(rows.into_iter().collect())
        })
    }

    fn abandon_contract(
        &self,
        character_id: u32,
        contract: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>> {
        Box::pin(SendFuture::new(async move {
            let key = [character_id.into(), contract.into()];
            self.run_on_shard(&contracts::abandon(None), &key).await
        }))
    }

    fn hand_in<'a>(
        &'a self,
        character_id: u32,
        hand_in: &'a HandIn,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Moved>, StoreError>> + Send + 'a>> {
        Box::pin(self.finish_hand_in(character_id, hand_in))
    }

    fn list_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FriendRecord>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .shard
                .prepare(
                    "SELECT friend_id, name FROM character_friends WHERE character_id = ? ORDER BY friend_id",
                )
                .bind(&[JsValue::from_f64(character_id.into())])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<FriendRow> = result.results().map_err(err)?;
            let friends = rows.into_iter().map(|row| FriendRecord {
                id: row.friend_id,
                name: row.name,
            });
            Ok(friends.collect())
        })
    }

    fn add_friend<'a>(
        &'a self,
        character_id: u32,
        friend: &'a FriendRecord,
        limit: u32,
    ) -> Pin<Box<dyn Future<Output = Result<AddFriend, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            // Checking the limit in the same statement makes this atomic.
            let stmt = self
                .shard
                .prepare(
                    "INSERT INTO character_friends (character_id, friend_id, name) SELECT ?1, ?2, ?3 WHERE (SELECT COUNT(*) FROM character_friends WHERE character_id = ?1 AND friend_id <> ?2) < ?4 ON CONFLICT (character_id, friend_id) DO UPDATE SET name = excluded.name WHERE name <> excluded.name RETURNING friend_id",
                )
                .bind(&[
                    JsValue::from_f64(character_id.into()),
                    JsValue::from_f64(friend.id.into()),
                    JsValue::from_str(&friend.name),
                    JsValue::from_f64(limit.into()),
                ])
                .map_err(err)?;
            let added: Option<u32> = SendFuture::new(stmt.first(Some("friend_id")))
                .await
                .map_err(err)?;
            if added.is_some() {
                return Ok(AddFriend::Added);
            }
            let stmt = self
                .shard
                .prepare(
                    "SELECT friend_id FROM character_friends WHERE character_id = ? AND friend_id = ?",
                )
                .bind(&[
                    JsValue::from_f64(character_id.into()),
                    JsValue::from_f64(friend.id.into()),
                ])
                .map_err(err)?;
            let existing: Option<u32> = SendFuture::new(stmt.first(Some("friend_id")))
                .await
                .map_err(err)?;
            Ok(existing.map_or(AddFriend::Full, |_| AddFriend::AlreadyAdded))
        })
    }

    fn remove_friend<'a>(
        &'a self,
        character_id: u32,
        friend_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(SendFuture::new(async move {
            self.run_on_shard(
                "DELETE FROM character_friends WHERE character_id = ? AND friend_id = ?",
                &[
                    JsValue::from_f64(character_id.into()),
                    JsValue::from_f64(friend_id.into()),
                ],
            )
            .await
        }))
    }

    fn clear_friends<'a>(
        &'a self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(SendFuture::new(async move {
            self.run_on_shard(
                "DELETE FROM character_friends WHERE character_id = ?",
                &[JsValue::from_f64(character_id.into())],
            )
            .await
        }))
    }

    fn delete_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        delete_at: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(SendFuture::new(async move {
            let params = [
                JsValue::from_str(account),
                JsValue::from_f64(character_id.into()),
                JsValue::from_f64(delete_at),
            ];
            self.change_character(shard_sql::delete_character(None), &params)
                .await
        }))
    }

    fn restore_character<'a>(
        &'a self,
        account: &'a str,
        character_id: u32,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(SendFuture::new(async move {
            let params = [
                JsValue::from_str(account),
                JsValue::from_f64(character_id.into()),
                JsValue::from_f64(now),
            ];
            self.change_character(shard_sql::restore_character(None), &params)
                .await
        }))
    }

    fn remove_deleted(
        &self,
        now: f64,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let select = shard_sql::removable_characters(None);
            let statements = std::iter::once(select).chain(shard_sql::remove_deleted(None));
            let statements = statements.map(|sql| {
                let stmt = self.shard.prepare(sql);
                stmt.bind(&[JsValue::from_f64(now)]).map_err(err)
            });
            let statements = statements.collect::<Result<_, _>>()?;
            self.change_all(statements).await
        })
    }

    fn allegiance_members(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MemberRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(shard_sql::allegiance_members(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<MemberRow> = result.results().map_err(err)?;
            let read = |stats: &str| serde_json::from_str(stats).ok();
            Ok(rows.into_iter().map(|row| row.into_record(read)).collect())
        })
    }

    fn swear(
        &self,
        vassal: u32,
        oath: Oath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>> {
        #[derive(serde::Deserialize)]
        struct Served {
            passed_up: u32,
        }
        Box::pin(async move {
            let statements = {
                let params = [
                    vassal.into(),
                    oath.patron.into(),
                    oath.sworn_at,
                    oath.played_at.into(),
                    u32::from(oath.passes_up).into(),
                ];
                let params = params.map(JsValue::from_f64);
                let [swear, serve] = shard_sql::swear(None);
                let swear = self.shard.prepare(swear).bind(&params[..3]).map_err(err)?;
                let serve = self.shard.prepare(serve).bind(&params).map_err(err)?;
                vec![swear, serve]
            };
            let results = self.run_batch(statements).await?;
            let [sworn, served] = &results[..] else {
                return Err(StoreError::new("a batch returned too little"));
            };
            let sworn: Vec<IdRow> = sworn.results().map_err(err)?;
            let served: Vec<Served> = served.results().map_err(err)?;
            let passed_up = served.first().map_or(0, |it| it.passed_up);
            Ok((!sworn.is_empty()).then_some(passed_up))
        })
    }

    fn pass_up<'a>(
        &'a self,
        passed: &'a [PassedUp],
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let passed = serde_json::to_string(passed).map_err(err)?;
            let statements = shard_sql::pass_up(None).map(|sql| {
                let statement = self.shard.prepare(sql);
                statement.bind(&[passed.as_str().into()]).map_err(err)
            });
            let statements = statements.into_iter().collect::<Result<_, _>>()?;
            self.run_batch(statements).await.map(|_| ())
        })
    }

    fn waiting_experience(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<u32, StoreError>> + Send + '_>> {
        Box::pin(SendFuture::new(async move {
            let statement = self.shard.prepare(shard_sql::waiting_experience(None));
            let id = JsValue::from_f64(character_id.into());
            let statement = statement.bind(&[id]).map_err(err)?;
            let waiting: Option<u32> = statement.first(Some("experience")).await.map_err(err)?;
            Ok(waiting.unwrap_or(0))
        }))
    }

    fn collect_experience<'a>(
        &'a self,
        character_id: u32,
        old: &'a CharacterStats,
        new: &'a CharacterStats,
        experience: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let Some(stored) = self.stored_stats(character_id).await? else {
                return Ok(false);
            };
            // As in `replace_stats`
            let parsed: CharacterStats = serde_json::from_str(&stored.stats).map_err(err)?;
            if parsed != *old {
                return Ok(false);
            }
            let new = serde_json::to_string(new).map_err(err)?;
            let statements = {
                let params = [
                    JsValue::from_f64(character_id.into()),
                    new.into(),
                    JsValue::from_f64(experience.into()),
                    stored.stats.into(),
                ];
                let [collect, clean_up] = shard_sql::collect_experience(None);
                let collect = self.shard.prepare(collect).bind(&params);
                let clean_up = self.shard.prepare(clean_up).bind(&params[..3]);
                vec![collect.map_err(err)?, clean_up.map_err(err)?]
            };
            Ok(!self.change_all(statements).await?.is_empty())
        })
    }

    fn allegiance_charters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Charters, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(shard_sql::allegiance_charters(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<CharterRow> = result.results().map_err(err)?;
            let charter =
                |json: &str| serde_json::from_str(json).unwrap_or_else(|_| Charter::unreadable());
            let charters = rows
                .iter()
                .map(|row| (row.monarch_id, charter(&row.charter)));
            Ok(charters.collect())
        })
    }

    fn change_allegiance<'a>(
        &'a self,
        monarch: u32,
        charter: &'a Charter,
        ended: &'a [(u32, u32)],
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let json = serde_json::to_string(charter).map_err(err)?;
            let ended = serde_json::to_string(ended).map_err(err)?;
            let statements = {
                let name = match charter.name() {
                    "" => JsValue::NULL,
                    name => name.into(),
                };
                let params = [
                    JsValue::from_f64(monarch.into()),
                    name,
                    ended.into(),
                    json.into(),
                ];
                let [change, end] = shard_sql::change_allegiance(None);
                let change = self.shard.prepare(change).bind(&params).map_err(err)?;
                let end = self.shard.prepare(end).bind(&params[..3]).map_err(err)?;
                vec![change, end]
            };
            Ok(!self.change_all(statements).await?.is_empty())
        })
    }

    fn break_oath(
        &self,
        vassal: u32,
        patron: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(SendFuture::new(async move {
            let params = [vassal, patron].map(|id| JsValue::from_f64(id.into()));
            self.change_character(shard_sql::break_oath(None), &params)
                .await
        }))
    }

    fn npcs(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<NpcRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(npcs::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<NpcRow> = result.results().map_err(err)?;
            let npcs = rows.iter();
            Ok(npcs
                .filter_map(|row| serde_json::from_str(&row.npc).ok())
                .collect())
        })
    }

    fn contracts(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<ContractRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(contracts::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<ContractRow> = result.results().map_err(err)?;
            let contracts = rows.iter();
            Ok(contracts
                .filter_map(|row| serde_json::from_str(&row.contract).ok())
                .collect())
        })
    }

    fn recipes(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RecipeRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(recipes::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<RecipeRow> = result.results().map_err(err)?;
            let recipes = rows.iter();
            Ok(recipes
                .filter_map(|row| serde_json::from_str(&row.recipe).ok())
                .collect())
        })
    }

    fn spells(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SpellRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(spells::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<SpellRow> = result.results().map_err(err)?;
            let spells = rows.iter();
            Ok(spells
                .filter_map(|row| serde_json::from_str(&row.spell).ok())
                .collect())
        })
    }

    fn monsters(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<MonsterRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(monsters::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<MonsterRow> = result.results().map_err(err)?;
            Ok(rows
                .iter()
                .filter_map(|row| serde_json::from_str(&row.monster).ok())
                .collect())
        })
    }

    fn treasure_details(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<DetailsRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(treasure::list_details(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<DetailsRow> = result.results().map_err(err)?;
            Ok(rows
                .iter()
                .filter_map(|row| serde_json::from_str(&row.details).ok())
                .collect())
        })
    }

    fn portals(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PortalRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(portals::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<PortalRow> = result.results().map_err(err)?;
            Ok(rows
                .iter()
                .filter_map(|row| serde_json::from_str(&row.portal).ok())
                .collect())
        })
    }
    fn owned_houses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<OwnedHouse>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(ownership::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<HouseRow> = result.results().map_err(err)?;
            let houses = rows.into_iter().map(|row| OwnedHouse {
                house: row.house,
                owner: row.owner,
                owner_name: row.owner_name,
                account: row.account,
                bought_at: row.bought_at,
                rent_since: row.rent_since,
                rent_paid: row.rent_paid,
                access: serde_json::from_str(&row.access).unwrap_or_default(),
            });
            Ok(houses.collect())
        })
    }

    fn last_house_purchase<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(ownership::last_purchase(None));
            let stmt = stmt.bind(&[JsValue::from_str(account)]).map_err(err)?;
            let found = SendFuture::new(stmt.first(Some("bought_at"))).await;
            found.map_err(err)
        })
    }

    fn buy_house<'a>(
        &'a self,
        character_id: u32,
        purchase: &'a Purchase,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(self.finish_purchase(character_id, purchase))
    }

    fn abandon_house(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<u32>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(ownership::abandon(None));
            let id = JsValue::from_f64(character_id.into());
            let stmt = stmt.bind(&[id]).map_err(err)?;
            let house = SendFuture::new(stmt.first(Some("house"))).await;
            house.map_err(err)
        })
    }

    fn pay_rent<'a>(
        &'a self,
        payer: u32,
        payment: &'a RentPayment,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(self.finish_rent(payer, payment))
    }

    fn collect_rent<'a>(
        &'a self,
        rent: &'a Rent,
        next: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(ownership::collect(None));
            let numbers = [rent.house, rent.owner, rent.since, rent.paid, next];
            let params = numbers.map(|it| JsValue::from_f64(it.into()));
            let stmt = stmt.bind(&params).map_err(err)?;
            let house = SendFuture::new(stmt.first::<u32>(Some("house"))).await;
            Ok(house.map_err(err)?.is_some())
        })
    }

    fn lose_house<'a>(
        &'a self,
        rent: &'a Rent,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(self.take_house(rent))
    }

    fn set_house_access<'a>(
        &'a self,
        house: u32,
        owner: u32,
        before: &'a Access,
        after: &'a Access,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let numbers = [house, owner].map(|it| JsValue::from_f64(it.into()));
            let before = serde_json::to_string(before).map_err(err)?;
            let after = serde_json::to_string(after).map_err(err)?;
            let params = [&numbers[..], &[before.into(), after.into()]].concat();
            let stmt = self.shard.prepare(ownership::set_access(None));
            let stmt = stmt.bind(&params).map_err(err)?;
            let changed = SendFuture::new(stmt.first::<u32>(Some("house"))).await;
            Ok(changed.map_err(err)?.is_some())
        })
    }

    fn forget_loss(
        &self,
        character_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(ownership::forget_loss(None));
            let id = JsValue::from_f64(character_id.into());
            let stmt = stmt.bind(&[id]).map_err(err)?;
            let owner = SendFuture::new(stmt.first::<u32>(Some("owner"))).await;
            Ok(owner.map_err(err)?.is_some())
        })
    }

    fn corpses(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<CorpseRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(corpses::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            result.results().map_err(err)
        })
    }

    fn add_corpse<'a>(
        &'a self,
        corpse: &'a CorpseRecord,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let number = |number: u32| JsValue::from_f64(number.into());
            let fields = [
                number(corpse.id),
                number(corpse.character_id),
                JsValue::from_str(&corpse.name),
                number(corpse.heritage_group),
                number(corpse.gender),
                JsValue::from_str(&corpse.killer),
                corpse.looter.map_or(JsValue::NULL, number),
                JsValue::from_str(&corpse.place),
                JsValue::from_f64(corpse.since),
                JsValue::from_f64(corpse.until),
            ];
            let stmt = self.shard.prepare(corpses::add(None));
            let stmt = stmt.bind(&fields).map_err(err)?;
            SendFuture::new(stmt.run()).await.map(drop).map_err(err)
        })
    }

    fn remove_corpse(
        &self,
        id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.shard.prepare(corpses::remove(None));
            let stmt = stmt.bind(&[JsValue::from_f64(id.into())]).map_err(err)?;
            SendFuture::new(stmt.run()).await.map(drop).map_err(err)
        })
    }

    fn fixtures(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FixtureRecord>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(fixtures::list(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<FixtureRow> = result.results().map_err(err)?;
            Ok(rows
                .iter()
                .filter_map(|row| serde_json::from_str(&row.fixture).ok())
                .collect())
        })
    }

    fn world_info(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<WorldInfo, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare("SELECT key, value FROM world_info");
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<WorldRow> = result.results().map_err(err)?;
            let mut info = WorldInfo {
                name: "gromnie".to_string(),
                max_connections: 1,
            };
            for row in rows {
                match row.key.as_str() {
                    "name" => info.name = row.value,
                    "max_connections" => {
                        if let Ok(n) = row.value.parse() {
                            info.max_connections = n;
                        }
                    }
                    _ => {}
                }
            }
            Ok(info)
        })
    }

    fn rooms(
        &self,
        landblock: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Option<Rooms>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self
                .world
                .prepare(room_store::get(None))
                .bind(&[JsValue::from_f64(landblock.into())])
                .map_err(err)?;
            let rows = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<RoomsRow> = rows.results().map_err(err)?;
            let parts: Vec<String> = rows.into_iter().map(|row| row.rooms).collect();
            room_store::from_parts(&parts)
        })
    }

    fn has_rooms(&self) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.world.prepare(room_store::exist(None));
            let has_rooms: Option<f64> = SendFuture::new(stmt.first(Some("has_rooms")))
                .await
                .map_err(err)?;
            Ok(has_rooms == Some(1.0))
        })
    }

    fn look_table(
        &self,
        heritage: u32,
        gender: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<LookTable>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let params = [heritage, gender].map(|number| JsValue::from_f64(number.into()));
            let stmt = self
                .world
                .prepare(look_store::get(None))
                .bind(&params)
                .map_err(err)?;
            let looks: Option<String> = SendFuture::new(stmt.first(Some("looks")))
                .await
                .map_err(err)?;
            let table = looks.map(|looks| serde_json::from_str(&looks));
            table.transpose().map_err(look_store::unreadable)
        })
    }

    fn clothing(
        &self,
        ids: Vec<u32>,
    ) -> Pin<Box<dyn Future<Output = Result<ClothingTables, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let ids = serde_json::to_string(&ids).map_err(err)?;
            let stmt = self
                .world
                .prepare(look_store::get_clothing(None))
                .bind(&[ids.into()])
                .map_err(err)?;
            let rows = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<ClothingRow> = rows.results().map_err(err)?;
            rows.into_iter()
                .map(|row| {
                    let clothing = serde_json::from_str(&row.clothing);
                    Ok((row.id, clothing.map_err(look_store::unreadable)?))
                })
                .collect()
        })
    }

    fn get_role<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Role, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .auth
                .prepare(moderation_store::get_role(None))
                .bind(&[JsValue::from_str(account)])
                .map_err(err)?;
            let row: Option<RoleRow> = SendFuture::new(stmt.first(None)).await.map_err(err)?;
            let name = row.map(|row| row.role);
            let Some(name) = name else {
                return Ok(Role::Player);
            };
            Role::from_name(&name)
                .ok_or_else(|| StoreError::new(format!("there's no role {name:?}")))
        })
    }

    fn get_sanctions<'a>(
        &'a self,
        account: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Sanctions, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            let stmt = self
                .auth
                .prepare(moderation_store::get_sanctions(None))
                .bind(&[JsValue::from_str(account)])
                .map_err(err)?;
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<SanctionRow> = result.results().map_err(err)?;
            let rows = rows.into_iter().map(|row| {
                let (until, reason) = (row.until, row.reason);
                (row.kind, Sanction { until, reason })
            });
            Ok(moderation_store::to_sanctions(rows))
        })
    }

    fn moderate<'a>(
        &'a self,
        role: Role,
        record: &'a Record,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreError>> + Send + 'a>> {
        Box::pin(async move {
            SendFuture::new(self.run(moderation_store::moderate(None, role, record))).await
        })
    }

    fn add_report<'a>(
        &'a self,
        report: &'a Report,
    ) -> Pin<Box<dyn Future<Output = Result<(), StoreError>> + Send + 'a>> {
        Box::pin(async move {
            SendFuture::new(self.run(moderation_store::add_report(None, report))).await?;
            Ok(())
        })
    }

    fn recent_reports(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Report>, StoreError>> + Send + '_>> {
        Box::pin(async move {
            let stmt = self.auth.prepare(moderation_store::recent_reports(None));
            let result = SendFuture::new(stmt.all()).await.map_err(err)?;
            let rows: Vec<ReportRow> = result.results().map_err(err)?;
            let reports = rows.into_iter().map(|row| Report {
                at: row.at,
                account: row.account,
                character: row.character,
                reported_account: row.reported_account,
                reported: row.reported,
                complaint: row.complaint,
            });
            Ok(reports.collect())
        })
    }
}
