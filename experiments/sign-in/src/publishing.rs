//! Publishes the sheets of characters.
//!
//! A game server signs a sheet when a character leaves the world, and now and then while it
//! stays, and sends it here. If the player allowed it, this writes the record to where they
//! chose, and shows the sheet if that's public. Otherwise it keeps nothing of it.

use std::sync::Arc;

use anyhow::Result;
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
};
use chrono::DateTime;
use gromnie_server_sheets::{
    COLLECTION, Checked, KEY_ID, PublicKey, Report, Submission, record_key,
};
use serde_json::{Value, json};

use crate::{
    App, Shared, broken, broken_page,
    characters::{Character, Characters, Place},
    error, moderation,
    oauth::{Access, Grant, NotRenewed, SignIn, kind},
    pages, refuse,
    servers::{self, Server},
    sessions::now,
};

/// A sheet with all skills has about 4 KB.
pub const MAX_BYTES: usize = 32 * 1024;
/// How far the clock of a server can be ahead, in seconds.
const AHEAD: u64 = 5 * 60;

/// The DID document of a game server, which has no website of its own.
pub async fn document<S: SignIn>(State(app): Shared<S>, Path(id): Path<String>) -> Response {
    let server = match app.servers.find_even_unlisted(&id) {
        Ok(server) => server,
        Err(err) => return broken("find a server", &err),
    };
    let key = server.and_then(|it| it.public_key().map(|key| (it, key)));
    let Some((server, key)) = key else {
        return refuse(StatusCode::NOT_FOUND, "no such server");
    };
    let did = server.did(&app.host);
    let document: Value = json!({
        "@context": ["https://www.w3.org/ns/did/v1", "https://w3id.org/security/multikey/v1"],
        "id": did,
        "verificationMethod": [{
            "id": format!("{did}#{KEY_ID}"),
            "type": "Multikey",
            "controller": did,
            "publicKeyMultibase": key.to_string(),
        }],
    });
    Json(document).into_response()
}

pub async fn character<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Path((id, name)): Path<(String, String)>,
) -> Response {
    let found = app.characters.find(&id, &name);
    let found = found.and_then(|found| {
        let Some((did, character)) = found else {
            return Ok(None);
        };
        Ok(character.sheet()?.map(|sheet| (did, character, sheet)))
    });
    let found = match found {
        Ok(found) => found,
        Err(err) => return broken_page("find a character", &err),
    };
    let server = match app.servers.find_shown(&id) {
        Ok(server) => server,
        Err(err) => return broken_page("find a server", &err),
    };
    let (Some((did, character, sheet)), Some(server)) = (found, server) else {
        let why = "There's no public character with that name on this server.";
        return error(StatusCode::NOT_FOUND, why);
    };
    let rkey = record_key(&server.did(&app.host), character.id);
    let address = format!("at://{did}/{COLLECTION}/{rkey}");
    let day = day(character.snapshot);
    let hide = match moderation::is_moderator(&app, &headers) {
        Ok(true) => pages::hide_character(&server.id, &did, character.id),
        Ok(false) => String::new(),
        Err(err) => return broken_page("find a visit", &err),
    };
    let page = pages::character(&server.name, &sheet, Some(&address), &day, &hide);
    Html(page).into_response()
}

/// Such as 2026-12-29.
pub fn day(snapshot: u64) -> String {
    let time = i64::try_from(snapshot).ok();
    let time = time.and_then(|it| DateTime::from_timestamp(it, 0));
    time.map_or(String::new(), |it| it.date_naive().to_string())
}

/// Keep what someone who just signed in allowed, in place of what they did before.
pub async fn replace_grant<S: SignIn>(
    app: &Arc<App<S>>,
    did: &str,
    grant: Option<Grant>,
) -> Result<()> {
    let characters = &app.characters;
    let _lock = characters.lock(did).await;
    let old = characters.grant(did)?;
    match grant {
        Some(grant) => characters.allow(did, &grant)?,
        None => characters.forbid(did)?,
    }
    // The player doesn't have to wait for that.
    let (app, did) = (app.clone(), did.to_owned());
    tokio::spawn(async move {
        if let Some(old) = old {
            app.sign_in.end(&did, &old).await;
        }
        // Something can be left from an earlier grant.
        let _lock = app.characters.lock(&did).await;
        if let Err(Unsettled::Broken(err)) = settle_all(&app, &did).await {
            eprintln!("couldn't settle characters: {err}");
        }
    });
    Ok(())
}

pub enum Unsettled {
    /// The player's provider says that the grant is over.
    Over,
    /// The provider can't be reached, or refused something.
    Unreachable,
    Broken(anyhow::Error),
}

impl From<anyhow::Error> for Unsettled {
    fn from(err: anyhow::Error) -> Self {
        Self::Broken(err)
    }
}

/// Bring all records of a player to where they want them. Hold their lock meanwhile. One that
/// doesn't work doesn't stop the others.
pub async fn settle_all<S: SignIn>(app: &App<S>, did: &str) -> Result<(), Unsettled> {
    let mut hand = Hand::new(app, did);
    let mut done = Ok(());
    for character in app.characters.of(did)? {
        match hand.settle(character).await {
            Ok(()) => {}
            Err(Unsettled::Unreachable) if hand.access.is_some() => {
                done = Err(Unsettled::Unreachable);
            }
            Err(err) => return Err(err),
        }
    }
    done
}

/// Changes the records of a player, with one renewal of the grant at most.
struct Hand<'a, S: SignIn> {
    app: &'a App<S>,
    did: &'a str,
    access: Option<Access>,
}

impl<'a, S: SignIn> Hand<'a, S> {
    fn new(app: &'a App<S>, did: &'a str) -> Self {
        let access = None;
        Self { app, did, access }
    }

    async fn access(&mut self, grant: &Grant) -> Result<&Access, Unsettled> {
        let (did, characters) = (self.did, &self.app.characters);
        let access = match self.access.take() {
            Some(access) => access,
            None => match self.app.sign_in.renew(did, grant).await {
                Ok((next, access)) => {
                    characters.allow(did, &next)?;
                    access
                }
                Err(NotRenewed::Over) => {
                    characters.forbid(did)?;
                    return Err(Unsettled::Over);
                }
                Err(NotRenewed::Failed(err)) => {
                    eprintln!("couldn't renew a grant: {}", kind(&err));
                    return Err(Unsettled::Unreachable);
                }
            },
        };
        Ok(self.access.insert(access))
    }

    /// Bring the record of a character to where the player wants it, and delete it elsewhere.
    /// Only keeps `character` if that worked, but always remembers where records can be.
    async fn settle(&mut self, mut character: Character) -> Result<(), Unsettled> {
        let (app, did) = (self.app, self.did);
        let characters = &app.characters;
        let Some(grant) = characters.grant(did)? else {
            return Err(Unsettled::Over);
        };
        let place = match character.place {
            _ if character.is_old => Place::Nowhere,
            // Never in public instead.
            Place::Private if !grant.private => Place::Nowhere,
            place => place,
        };
        let rkey = record_key(&servers::did(&app.host, &character.server), character.id);

        for old in character.traces.clone() {
            // The provider would refuse to delete a private one without the permission. It stays
            // a trace, for a later grant.
            if old == place || (old == Place::Private && !grant.private) {
                continue;
            }
            let access = self.access(&grant).await?;
            let deleted = app.sign_in.delete(access, old, &rkey).await;
            deleted.map_err(|err| unreachable("delete", &err))?;
            character.traces.retain(|it| *it != old);
            characters.mark(did, &character)?;
        }
        if place == Place::Nowhere {
            character.record = None;
        } else if let Some(record) = character.record.take_if(|_| !character.is_saved) {
            let access = self.access(&grant).await?;
            // It can be there even if the answer doesn't arrive.
            if !character.traces.contains(&place) {
                character.traces.push(place);
            }
            characters.mark(did, &character)?;
            let written = app.sign_in.write(access, place, &rkey, &record).await;
            written.map_err(|err| unreachable("write", &err))?;
            character.record = Some(record);
            character.is_saved = true;
        }
        if character.is_old && character.traces.is_empty() {
            return Ok(characters.forget(did, &character)?);
        }
        Ok(characters.save(did, &character)?)
    }
}

fn unreachable(what: &str, err: &anyhow::Error) -> Unsettled {
    eprintln!("couldn't {what} a record: {}", kind(err));
    Unsettled::Unreachable
}

/// Which server says that it signed this: its DID, the server and its key.
fn sender<'a, S: SignIn>(
    app: &App<S>,
    signed: &'a Value,
) -> Result<(&'a str, Server, PublicKey), Response> {
    let from = signed["server"].as_str().unwrap_or_default();
    let server = app.servers.find_did(&app.host, from);
    let server = server.map_err(|err| broken("find a server", &err))?;
    let known = server.and_then(|it| it.public_key().map(|key| (from, it, key)));
    known.ok_or_else(|| refuse(StatusCode::FORBIDDEN, "this site doesn't know that server"))
}

fn is_ahead(snapshot: u64) -> bool {
    snapshot > now().unwrap_or_default().unsigned_abs() + AHEAD
}

/// Take a report from a game server. If it started over, the records of its old characters
/// are deleted. Each report tries that again where it didn't work.
pub async fn take_report<S: SignIn>(State(app): Shared<S>, Json(signed): Json<Value>) -> Response {
    let (from, server, key) = match sender(&app, &signed) {
        Ok(found) => found,
        Err(answer) => return answer,
    };
    let report = match Report::check(&signed, from, &key).await {
        Ok(report) => report,
        Err(err) => return refuse(StatusCode::FORBIDDEN, &err.to_string()),
    };
    // Nothing could come from a world that begins later.
    if is_ahead(report.snapshot) || report.since > report.snapshot {
        return refuse(StatusCode::BAD_REQUEST, "the server's clock is wrong");
    }
    if let Err(err) = app.characters.save_report(&server.id, &report) {
        return broken("keep a report", &err);
    }
    tokio::spawn(async move {
        if let Err(err) = delete_old(&app).await {
            eprintln!("couldn't delete old characters: {err}");
        }
    });
    StatusCode::NO_CONTENT.into_response()
}

async fn delete_old<S: SignIn>(app: &App<S>) -> Result<()> {
    for did in app.characters.owners_of_old()? {
        let _lock = app.characters.lock(&did).await;
        if let Err(Unsettled::Broken(err)) = settle_all(app, &did).await {
            return Err(err);
        }
    }
    Ok(())
}

/// Take a sheet from a game server. The signature shows that it's from there.
pub async fn take<S: SignIn>(
    State(app): Shared<S>,
    Json(submission): Json<Submission>,
) -> Response {
    let (from, server, key) = match sender(&app, &submission.record) {
        Ok(found) => found,
        Err(answer) => return answer,
    };
    let checked = match submission.check(from, &key).await {
        Ok(checked) => checked,
        Err(err) => return refuse(StatusCode::FORBIDDEN, &err.to_string()),
    };
    if is_ahead(checked.snapshot) {
        return refuse(StatusCode::BAD_REQUEST, "the server's clock is ahead");
    }
    // Anyone can register a server, and could make up characters of others.
    match app.servers.has_player(&server, &submission.did) {
        Ok(true) => {}
        // The server doesn't have to know that.
        Ok(false) => return StatusCode::NO_CONTENT.into_response(),
        Err(err) => return broken("find a player", &err),
    }
    // This goes on if the server hangs up, or a grant could be used without keeping the next.
    match tokio::spawn(publish(app, server.id, submission, checked)).await {
        Ok(response) => response,
        Err(err) => broken("publish a sheet", &err),
    }
}

async fn publish<S: SignIn>(
    app: Arc<App<S>>,
    server: String,
    Submission { did, record }: Submission,
    checked: Checked,
) -> Response {
    let _lock = app.characters.lock(&did).await;
    let done = async {
        let Some(character) = renewed(&app.characters, &server, &did, record, &checked)? else {
            return Ok(());
        };
        Hand::new(&app, &did).settle(character).await
    };
    match done.await {
        // The server doesn't have to know who allowed this, or what they chose.
        Ok(()) | Err(Unsettled::Over) => StatusCode::NO_CONTENT.into_response(),
        Err(Unsettled::Unreachable) => {
            let why = "the player's provider didn't take it";
            refuse(StatusCode::BAD_GATEWAY, why)
        }
        Err(Unsettled::Broken(err)) => broken("publish a sheet", &err),
    }
}

/// The character with its new sheet, unless the player didn't allow this, or it isn't new.
fn renewed(
    characters: &Characters,
    server: &str,
    did: &str,
    record: Value,
    checked: &Checked,
) -> Result<Option<Character>> {
    if characters.grant(did)?.is_none() {
        return Ok(None);
    }
    let since = characters.report(server)?.map_or(0, |it| it.since);
    if checked.snapshot < since {
        return Ok(None);
    }
    let sheet = &checked.sheet;
    let mut character = match characters.get(server, did, sheet.character_id)? {
        // Someone sent it again, or an old one. Anyone can, as they're public.
        Some(known) if known.snapshot >= checked.snapshot => return Ok(None),
        Some(known) if !known.is_old => known,
        old => {
            let place = characters.player(did)?.new;
            let mut new = Character::new(server, sheet, checked.snapshot, place);
            if let Some(old) = old {
                // It had the same ID, and so the same record. Until this one is written, it
                // counts as the old one, so that each report tries to delete that.
                new.traces = old.traces;
                new.snapshot = old.snapshot;
            }
            characters.save(did, &new)?;
            new
        }
    };
    character.name.clone_from(&sheet.name);
    character.snapshot = checked.snapshot;
    character.record = Some(record);
    character.is_saved = false;
    Ok(Some(character))
}
