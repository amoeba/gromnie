//! Publishes the sheets of characters.
//!
//! A game server signs a sheet when a character leaves the world, and now and then while it
//! stays, and sends it here. If the player allowed it, this writes the record to their
//! repository, and shows the sheet. Otherwise it keeps nothing of it.

use std::sync::Arc;

use anyhow::Result;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Response},
};
use chrono::DateTime;
use gromnie_server_sheets::{Checked, KEY_ID, Submission};
use serde_json::{Value, json};

use crate::{
    App, Shared, broken,
    characters::Published,
    error,
    oauth::{Grant, NotRenewed, SignIn, kind},
    pages, refuse,
    sessions::now,
};

/// A sheet with all skills has about 4 KB.
pub const MAX_BYTES: usize = 32 * 1024;
/// How far the clock of a server can be ahead, in seconds.
const AHEAD: u64 = 5 * 60;

/// The DID document of a game server, which has no website of its own.
pub async fn document<S: SignIn>(State(app): Shared<S>, Path(id): Path<String>) -> Response {
    let server = app.servers.iter().find(|it| it.id == id);
    let key = server.and_then(|it| Some((it, it.public_key()?)));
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
    Path((id, name)): Path<(String, String)>,
) -> Response {
    let found = match app.characters.find(&id, &name) {
        Ok(found) => found,
        Err(err) => {
            eprintln!("couldn't find a character: {err}");
            return error(StatusCode::INTERNAL_SERVER_ERROR, "Something is broken.");
        }
    };
    let server = app.servers.iter().find(|it| it.id == id);
    let (Some(it), Some(server)) = (found, server) else {
        let why = "There's no public character with that name on this server.";
        return error(StatusCode::NOT_FOUND, why);
    };
    let day = i64::try_from(it.snapshot).ok();
    let day = day.and_then(|it| DateTime::from_timestamp(it, 0));
    let day = day.map_or(String::new(), |it| it.date_naive().to_string());
    Html(pages::character(server, &it.sheet, &it.address, &day)).into_response()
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
    if let Some(old) = old {
        // The player doesn't have to wait for that.
        let (app, did) = (app.clone(), did.to_owned());
        tokio::spawn(async move { app.sign_in.end(&did, &old).await });
    }
    Ok(())
}

/// Take a sheet from a game server. The signature shows that it's from there.
pub async fn take<S: SignIn>(
    State(app): Shared<S>,
    Json(submission): Json<Submission>,
) -> Response {
    let from = submission.record["server"].as_str().unwrap_or_default();
    let mut servers = app.servers.iter();
    let server = servers.find(|it| it.did(&app.host) == from);
    let known = server.and_then(|it| Some((it, it.public_key()?)));
    let Some((server, key)) = known else {
        return refuse(StatusCode::FORBIDDEN, "this site doesn't know that server");
    };
    let checked = match submission.check(from, &key).await {
        Ok(checked) => checked,
        Err(err) => return refuse(StatusCode::FORBIDDEN, &err.to_string()),
    };
    let now = now().unwrap_or_default().unsigned_abs();
    if checked.snapshot > now + AHEAD {
        return refuse(StatusCode::BAD_REQUEST, "the server's clock is ahead");
    }
    // This goes on if the server hangs up, or a grant could be used without keeping the next.
    let server = server.id.clone();
    match tokio::spawn(publish(app, server, submission, checked)).await {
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
    let Checked {
        sheet,
        snapshot,
        rkey,
    } = checked;
    let characters = &app.characters;
    let _lock = characters.lock(&did).await;
    let grant = match characters.grant(&did) {
        Ok(Some(grant)) => grant,
        // The server doesn't have to know who allowed this.
        Ok(None) => return StatusCode::NO_CONTENT.into_response(),
        Err(err) => return broken("find a grant", &err),
    };
    match characters.snapshot(&server, &did, sheet.character_id) {
        // Someone sent it again, or an old one. Anyone can, as they're public.
        Ok(Some(newest)) if newest >= snapshot => return StatusCode::NO_CONTENT.into_response(),
        Ok(_) => {}
        Err(err) => return broken("find a character", &err),
    }
    let unreachable = || {
        let why = "the player's provider didn't take it";
        refuse(StatusCode::BAD_GATEWAY, why)
    };
    let access = match app.sign_in.renew(&did, &grant).await {
        Ok((next, access)) => {
            if let Err(err) = characters.allow(&did, &next) {
                return broken("keep a grant", &err);
            }
            access
        }
        Err(NotRenewed::Over) => {
            return match characters.forbid(&did) {
                Ok(()) => StatusCode::NO_CONTENT.into_response(),
                Err(err) => broken("forget a grant", &err),
            };
        }
        Err(NotRenewed::Failed(err)) => {
            eprintln!("couldn't renew a grant: {}", kind(&err));
            return unreachable();
        }
    };
    let address = match app.sign_in.write(&access, &rkey, record).await {
        Ok(address) => address,
        Err(err) => {
            eprintln!("couldn't write a record: {}", kind(&err));
            return unreachable();
        }
    };
    let published = Published {
        did,
        server,
        snapshot,
        address,
        sheet,
    };
    match characters.add(&published) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => broken("keep a sheet", &err),
    }
}
