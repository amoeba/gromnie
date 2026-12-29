//! Signs players in with their AT Protocol identity, and gives their launcher a login ticket
//! for a game server.
//!
//! 1. The launcher opens `/sign-in` in the browser. It says which server and account, on
//!    which port of the player's computer it listens, and the hash of a secret.
//! 2. The player types their handle, and signs in at their own provider.
//! 3. The browser goes back to the launcher with a code. If it's on another computer, it shows
//!    the code instead, and the player types it.
//! 4. The launcher trades the code and its secret for a ticket. So a code alone is useless,
//!    such as one from the browser's history.
//!
//! It only finds out who someone is. Which accounts are theirs is up to the game server.

pub mod keys;
pub mod logins;
pub mod oauth;
mod pages;
pub mod servers;

use std::{sync::Arc, time::SystemTime};

use atproto_identity::validation::is_valid_handle;
use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use gromnie_server_core::tickets::{Ticket, TicketKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    logins::{Logins, Request},
    oauth::SignIn,
    servers::Server,
};

/// How long someone can log in to the game with a ticket. The client starts in between.
const TICKET_SECONDS: u64 = 120;

/// It ties a login to the browser that it began in, so that nobody can make someone else
/// finish theirs. Browsers only take this name for the whole host, over HTTPS.
const COOKIE: &str = "__Host-login";

pub struct App<S: SignIn> {
    pub sign_in: S,
    pub servers: Vec<Server>,
    pub ticket_key: TicketKey,
    /// What `/client-metadata.json` says.
    pub metadata: Value,
    pub logins: Logins<S::Flow>,
}

type Shared<S> = State<Arc<App<S>>>;

pub fn router<S: SignIn>(app: App<S>) -> Router {
    Router::new()
        .route("/", get(home::<S>))
        .route("/servers", get(servers::<S>))
        .route("/client-metadata.json", get(metadata::<S>))
        .route("/sign-in", get(ask::<S>).post(begin::<S>))
        .route("/callback", get(callback::<S>))
        .route("/ticket", post(ticket::<S>))
        .layer(axum::middleware::map_response(protect))
        .with_state(Arc::new(app))
}

/// No scripts, no frames, and nothing for others in the addresses.
async fn protect(mut response: Response) -> Response {
    for (name, value) in [
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'",
        ),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        let headers = response.headers_mut();
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

fn error(status: StatusCode, text: &str) -> Response {
    (status, Html(pages::error(text))).into_response()
}

async fn home<S: SignIn>(State(app): Shared<S>) -> Html<String> {
    Html(pages::home(&app.servers, &app.ticket_key.public()))
}

async fn servers<S: SignIn>(State(app): Shared<S>) -> Json<Vec<Server>> {
    Json(app.servers.clone())
}

async fn metadata<S: SignIn>(State(app): Shared<S>) -> Json<Value> {
    Json(app.metadata.clone())
}

/// Returns the server that a request is for, or why it makes no sense.
fn check<'a, S: SignIn>(app: &'a App<S>, request: &Request) -> Result<&'a Server, &'static str> {
    request.check()?;
    let mut servers = app.servers.iter();
    let server = servers.find(|server| server.id == request.server);
    server.ok_or("This site doesn't know that game server.")
}

async fn ask<S: SignIn>(State(app): Shared<S>, Query(request): Query<Request>) -> Response {
    match check(&app, &request) {
        Ok(server) => Html(pages::sign_in(server, &request, "", None)).into_response(),
        Err(why) => error(StatusCode::BAD_REQUEST, why),
    }
}

#[derive(Deserialize)]
struct Begin {
    handle: String,
    // Not flattened, as numbers don't work in forms then.
    server: String,
    #[serde(default)]
    account: String,
    port: u16,
    challenge: String,
    #[serde(default)]
    elsewhere: bool,
}

async fn begin<S: SignIn>(State(app): Shared<S>, Form(form): Form<Begin>) -> Response {
    let mut request = Request {
        server: form.server,
        account: form.account,
        port: form.port,
        challenge: form.challenge,
        elsewhere: form.elsewhere,
    };
    let server = match check(&app, &request) {
        Ok(server) => server,
        Err(why) => return error(StatusCode::BAD_REQUEST, why),
    };
    let handle = form.handle.trim().trim_start_matches('@');
    let account = if request.account.is_empty() {
        // Handles can be typed in several ways, but they're all the same account.
        is_valid_handle(handle)
    } else {
        Some(request.account.clone())
    };
    let Some(account) = account else {
        let why = "Type your handle, such as you.bsky.social.";
        let page = pages::sign_in(server, &request, handle, Some(why));
        return (StatusCode::BAD_REQUEST, Html(page)).into_response();
    };
    let Some(_place) = app.logins.place() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Too busy. Try again soon.");
    };
    let started = match app.sign_in.begin(handle).await {
        Ok(started) => started,
        Err(err) => {
            // It may name the player, so it isn't logged.
            drop(err);
            let why = "Couldn't reach the provider of that handle. Is it spelled right?";
            let page = pages::sign_in(server, &request, handle, Some(why));
            return (StatusCode::BAD_GATEWAY, Html(page)).into_response();
        }
    };
    // Not before, as the player can correct the handle.
    request.account = account;
    if !app.logins.start(&started.state, request, started.flow) {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Too busy. Try again soon.");
    }
    let cookie = format!(
        "{COOKIE}={}; Path=/; Max-Age={}; Secure; HttpOnly; SameSite=Lax",
        started.state,
        logins::SIGN_IN_TIME.as_secs()
    );
    let cookie = [(header::SET_COOKIE, cookie)];
    (cookie, Redirect::to(&started.page)).into_response()
}

#[derive(Deserialize)]
struct Callback {
    #[serde(default)]
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
}

async fn callback<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Query(callback): Query<Callback>,
) -> Response {
    // Before the login is used up, so that the player can reload the page.
    let Some(_place) = app.logins.place() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Too busy. Reload this page soon.",
        );
    };
    let cookies = headers.get_all(header::COOKIE).iter();
    let mut cookies = cookies.filter_map(|it| it.to_str().ok()?.split("; ").find_map(cookie));
    let login = match cookies.next() {
        Some(state) if state == callback.state => app.logins.finish(state),
        _ => None,
    };
    let Some((request, flow)) = login else {
        let why = "This login is over, or began in another browser. Start it again.";
        return error(StatusCode::BAD_REQUEST, why);
    };
    let launcher = |query: &str| {
        Redirect::to(&format!("http://127.0.0.1:{}/?{query}", request.port)).into_response()
    };
    let failed = |why: &str| {
        if request.elsewhere {
            let why = "You weren't signed in. Open the link again to try once more.";
            error(StatusCode::BAD_REQUEST, why)
        } else {
            launcher(&format!("error={why}"))
        }
    };
    let Some(code) = callback.code else {
        if callback.error.as_deref() == Some("access_denied") {
            return failed("refused");
        }
        eprintln!("a provider didn't sign someone in, but they didn't refuse");
        return failed("failed");
    };
    match app
        .sign_in
        .finish(flow, &code, callback.iss.as_deref())
        .await
    {
        Ok(did) => {
            let code = app.logins.make_code(did, request.clone());
            if request.elsewhere {
                Html(pages::code(&code)).into_response()
            } else {
                launcher(&format!("code={code}"))
            }
        }
        Err(err) => {
            eprintln!("a sign-in failed: {}", oauth::kind(&err));
            failed("failed")
        }
    }
}

fn cookie(text: &str) -> Option<&str> {
    text.strip_prefix(COOKIE)?.strip_prefix('=')
}

#[derive(Deserialize)]
struct Trade {
    code: String,
    secret: String,
}

#[derive(Serialize)]
struct Traded<'a> {
    ticket: String,
    account: &'a str,
    server: &'a Server,
}

async fn ticket<S: SignIn>(State(app): Shared<S>, Json(trade): Json<Trade>) -> Response {
    let Some((did, request)) = app.logins.trade(&trade.code, &trade.secret) else {
        let why = json!({"error": "the code is wrong, was used before, or is too old"});
        return (StatusCode::BAD_REQUEST, Json(why)).into_response();
    };
    let made = check(&app, &request)
        .map_err(String::from)
        .and_then(|server| {
            let now = SystemTime::UNIX_EPOCH.elapsed();
            let expires = now.map_err(|err| err.to_string())?.as_secs() + TICKET_SECONDS;
            let ticket = Ticket::new(&server.id, &request.account, &did, expires)?;
            let ticket = app.ticket_key.sign(&ticket)?;
            Ok((ticket, server))
        });
    match made {
        Ok((ticket, server)) => Json(Traded {
            ticket,
            account: &request.account,
            server,
        })
        .into_response(),
        Err(err) => {
            eprintln!("couldn't make a ticket: {err}");
            let why = Json(json!({"error": "couldn't make a ticket"}));
            (StatusCode::INTERNAL_SERVER_ERROR, why).into_response()
        }
    }
}
