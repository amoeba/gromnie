//! Where players choose which of their characters are public.

use std::{collections::HashMap, sync::Arc};

use anyhow::Result;
use axum::{
    Form,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use serde::Deserialize;

use crate::{
    App, Shared, broken_page,
    characters::{Character, Place, Player},
    cookie, error,
    oauth::SignIn,
    pages,
    publishing::{Unsettled, day, settle_all},
    sessions::UNUSED_DAYS,
};

pub const PATH: &str = "/account";
/// Browsers only take this name for the whole host, over HTTPS.
const COOKIE: &str = "__Host-visit";

/// Let the browser of someone who just signed in into their account.
pub fn enter<S: SignIn>(app: &App<S>, did: &str, handle: Option<String>) -> Response {
    let start = || {
        let player = app.characters.player(did)?;
        app.characters
            .save_player(did, &Player { handle, ..player })?;
        app.visits.start(did)
    };
    match start() {
        Ok(token) => with_cookie(&token, UNUSED_DAYS * 24 * 60 * 60, PATH),
        Err(err) => broken_page("start a visit", &err),
    }
}

fn with_cookie(token: &str, seconds: u64, next: &str) -> Response {
    let cookie =
        format!("{COOKIE}={token}; Path=/; Max-Age={seconds}; Secure; HttpOnly; SameSite=Lax");
    ([(header::SET_COOKIE, cookie)], Redirect::to(next)).into_response()
}

/// Whose browser this is, if someone is signed in on this site.
pub fn signed_in<S: SignIn>(app: &App<S>, headers: &HeaderMap) -> Result<Option<String>> {
    app.visits.find(cookie(headers, COOKIE).unwrap_or_default())
}

/// The same for the start page, with what it says about them.
pub fn card<S: SignIn>(app: &App<S>, headers: &HeaderMap) -> Result<Option<pages::Visitor>> {
    let Some(did) = signed_in(app, headers)? else {
        return Ok(None);
    };
    let characters = app.characters.of(&did)?;
    Ok(Some(pages::Visitor {
        handle: app.characters.player(&did)?.handle,
        characters: characters.iter().filter(|it| is_shown(it)).count() as u64,
        is_moderator: app.moderators.contains(&did),
        did,
    }))
}

/// Not those that this forgot, or that don't exist anymore.
fn is_shown(character: &Character) -> bool {
    !character.name.is_empty() && !character.is_old
}

/// Whose browser this is, or what to answer if nobody is signed in.
pub fn visitor<S: SignIn>(app: &App<S>, headers: &HeaderMap) -> Result<String, Response> {
    match signed_in(app, headers) {
        Ok(Some(did)) => Ok(did),
        Ok(None) => Err(Redirect::to("/sign-in").into_response()),
        Err(err) => Err(broken_page("find a visit", &err)),
    }
}

/// The same for a form, which has to be from this site. Cookies alone don't show that:
/// browsers also send them with forms on other names of the domain, such as players' handles.
pub fn sender<S: SignIn>(app: &App<S>, headers: &HeaderMap) -> Result<String, Response> {
    let from = headers.get("sec-fetch-site");
    if from.is_none_or(|it| it != "same-origin") {
        let why = "That didn't come from this site, or your browser is too old to tell.";
        return Err(error(StatusCode::FORBIDDEN, why));
    }
    visitor(app, headers)
}

#[derive(Deserialize)]
pub struct Shown {
    /// Whether not all choices worked.
    #[serde(default)]
    unsaved: bool,
    /// Whether not everything could be deleted.
    #[serde(default)]
    undeleted: bool,
}

pub async fn show<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Query(shown): Query<Shown>,
) -> Response {
    let did = match visitor(&app, &headers) {
        Ok(did) => did,
        Err(answer) => return answer,
    };
    let page = || {
        let characters = &app.characters;
        let grant = characters.grant(&did)?;
        let mut all = characters.of(&did)?;
        let private_left = all.iter().any(|it| it.traces.contains(&Place::Private));
        all.retain(is_shown);
        anyhow::Ok(pages::account(&pages::Account {
            did: &did,
            player: &characters.player(&did)?,
            private: grant.map(|it| it.private),
            private_left,
            characters: &all,
            servers: &app.servers.all_even_unlisted()?,
            unsaved: shown.unsaved,
            undeleted: shown.undeleted,
        }))
    };
    match page() {
        Ok(page) => Html(page).into_response(),
        Err(err) => broken_page("show an account", &err),
    }
}

/// A character of the player who's signed in, also a private one.
pub async fn character<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Path((server, id)): Path<(String, u32)>,
) -> Response {
    let did = match visitor(&app, &headers) {
        Ok(did) => did,
        Err(answer) => return answer,
    };
    let find = || {
        let found = app.characters.get(&server, &did, id)?;
        let Some(it) = found.filter(|it| !it.is_old) else {
            return Ok(None);
        };
        let name = app.servers.find_even_unlisted(&server)?.map(|it| it.name);
        let name = name.unwrap_or_else(|| server.clone());
        anyhow::Ok(it.sheet()?.map(|sheet| (it.snapshot, sheet, name)))
    };
    match find() {
        Ok(Some((snapshot, sheet, name))) => {
            Html(pages::character(&name, &sheet, None, &day(snapshot), "")).into_response()
        }
        Ok(None) => error(StatusCode::NOT_FOUND, "There's no sheet of that character."),
        Err(err) => broken_page("show a character", &err),
    }
}

/// Which characters go where, as `SERVER/ID`, and `new` for new ones.
pub async fn save<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    let did = match sender(&app, &headers) {
        Ok(did) => did,
        Err(answer) => return answer,
    };
    let mut choices = HashMap::new();
    for (name, place) in form {
        let Some(place) = Place::from_name(&place) else {
            return error(StatusCode::BAD_REQUEST, "There's no such choice.");
        };
        choices.insert(name, place);
    }
    // This goes on if the browser hangs up, or a grant could be used without keeping the next.
    let saved = tokio::spawn(async move {
        let characters = &app.characters;
        let _lock = characters.lock(&did).await;
        if let Some(new) = choices.get("new") {
            let player = characters.player(&did)?;
            characters.save_player(
                &did,
                &Player {
                    new: *new,
                    ..player
                },
            )?;
        }
        for it in characters.of(&did)? {
            if let Some(place) = choices.get(&format!("{}/{}", it.server, it.id)) {
                characters.move_to(&did, &it.server, it.id, *place)?;
            }
        }
        if characters.grant(&did)?.is_none() {
            return Ok(());
        }
        settle_all(&app, &did).await
    });
    back(saved.await, "/account?unsaved=true")
}

/// Delete all that this wrote, and stop writing more.
pub async fn delete<S: SignIn>(State(app): Shared<S>, headers: HeaderMap) -> Response {
    let did = match sender(&app, &headers) {
        Ok(did) => did,
        Err(answer) => return answer,
    };
    let deleted = tokio::spawn(delete_all(app, did)).await;
    back(deleted, "/account?undeleted=true")
}

async fn delete_all<S: SignIn>(app: Arc<App<S>>, did: String) -> Result<(), Unsettled> {
    let characters = &app.characters;
    let _lock = characters.lock(&did).await;
    for it in characters.of(&did)? {
        characters.move_to(&did, &it.server, it.id, Place::Nowhere)?;
    }
    // Also if the rest fails, or if they allow it again.
    let player = characters.player(&did)?;
    let new = Place::Nowhere;
    characters.save_player(&did, &Player { new, ..player })?;
    settle_all(&app, &did).await?;
    let grant = characters.grant(&did)?;
    characters.forbid(&did)?;
    if let Some(grant) = grant {
        app.sign_in.end(&did, &grant).await;
    }
    Ok(())
}

/// Return to the account page, or to `failed` if the provider didn't do it all.
fn back(done: Result<Result<(), Unsettled>, tokio::task::JoinError>, failed: &str) -> Response {
    match done {
        Ok(Ok(())) => Redirect::to(PATH).into_response(),
        Ok(Err(Unsettled::Over | Unsettled::Unreachable)) => Redirect::to(failed).into_response(),
        Ok(Err(Unsettled::Broken(err))) => broken_page("change an account", &err),
        Err(err) => broken_page("change an account", &err),
    }
}

pub async fn sign_out<S: SignIn>(State(app): Shared<S>, headers: HeaderMap) -> Response {
    if let Err(answer) = sender(&app, &headers) {
        return answer;
    }
    match app.visits.end(cookie(&headers, COOKIE).unwrap_or_default()) {
        Ok(()) => with_cookie("", 0, "/"),
        Err(err) => broken_page("end a visit", &err),
    }
}
