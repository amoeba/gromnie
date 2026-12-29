//! Where moderators hide characters and servers from this site, such as for their names.
//!
//! That changes nothing elsewhere: records are the players' own, and people can still play on a
//! hidden server.

use std::collections::HashSet;

use anyhow::{Result, ensure};
use axum::{
    Form,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use serde::Deserialize;

use crate::{App, Shared, account, broken_page, error, oauth::SignIn, pages};

pub const PATH: &str = "/moderation";

/// Read DIDs with commas between them.
pub fn read(list: &str) -> Result<HashSet<String>> {
    let dids = list.split(',').map(str::trim).filter(|it| !it.is_empty());
    let dids: HashSet<String> = dids.map(Into::into).collect();
    // Handles can change hands.
    let are_dids = dids.iter().all(|it| it.starts_with("did:"));
    ensure!(are_dids, "moderators have to be DIDs, not handles");
    Ok(dids)
}

/// Whether a moderator is looking at a page.
pub fn is_moderator<S: SignIn>(app: &App<S>, headers: &HeaderMap) -> Result<bool> {
    let did = account::signed_in(app, headers)?;
    Ok(did.is_some_and(|it| app.moderators.contains(&it)))
}

fn check<S: SignIn>(app: &App<S>, did: String) -> Result<String, Response> {
    if app.moderators.contains(&did) {
        return Ok(did);
    }
    Err(error(StatusCode::FORBIDDEN, "Only moderators can do that."))
}

/// What's hidden.
pub async fn show<S: SignIn>(State(app): Shared<S>, headers: HeaderMap) -> Response {
    let did = account::visitor(&app, &headers);
    if let Err(answer) = did.and_then(|did| check(&app, did)) {
        return answer;
    }
    let page = || {
        let servers = app.servers.all_even_unlisted()?;
        let hidden = app.servers.hidden()?;
        let characters = app.characters.hidden()?;
        anyhow::Ok(pages::moderation(&servers, &hidden, &characters))
    };
    match page() {
        Ok(page) => Html(page).into_response(),
        Err(err) => broken_page("show what's hidden", &err),
    }
}

/// A character, or a whole server without `did` and `id`.
#[derive(Deserialize)]
pub struct Change {
    server: String,
    did: Option<String>,
    id: Option<u32>,
    hide: bool,
}

pub async fn change<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Form(form): Form<Change>,
) -> Response {
    let did = account::sender(&app, &headers);
    let moderator = match did.and_then(|did| check(&app, did)) {
        Ok(did) => did,
        Err(answer) => return answer,
    };
    let Change {
        server, did, id, ..
    } = form;
    let change = || {
        let character = match (&did, id) {
            (Some(did), Some(id)) => Some((did, id)),
            (None, None) => None,
            _ => return Ok(false),
        };
        match character {
            Some((did, id)) if form.hide => {
                if app.characters.get(&server, did, id)?.is_none() {
                    return Ok(false);
                }
                app.characters.hide(&server, did, id, &moderator)?;
            }
            Some((did, id)) => app.characters.show(&server, did, id)?,
            None if form.hide => {
                if app.servers.find_even_unlisted(&server)?.is_none() {
                    return Ok(false);
                }
                app.servers.hide(&server, &moderator)?;
            }
            None => app.servers.show(&server)?,
        }
        anyhow::Ok(true)
    };
    match change() {
        Ok(true) => Redirect::to(PATH).into_response(),
        Ok(false) => error(StatusCode::NOT_FOUND, "There's nothing like that here."),
        Err(err) => broken_page("hide or show something", &err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moderators_are_dids() {
        assert!(read("").unwrap().is_empty());
        let two = read("did:plc:a, did:web:b.example.org,").unwrap();
        assert_eq!(two.len(), 2);
        assert!(two.contains("did:web:b.example.org"));
        assert!(read("bob.example.org").is_err());
    }
}
