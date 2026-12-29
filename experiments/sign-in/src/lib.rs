//! Signs players in with their AT Protocol identity, and gives their launcher login tickets
//! for game servers.
//!
//! 1. The launcher opens `/sign-in` in the browser. It says on which port of the player's
//!    computer it listens, and the hash of a secret.
//! 2. The player types their handle, and signs in at their own provider.
//! 3. The browser goes back to the launcher with a code. If it's on another computer, it shows
//!    the code instead, and the player types it.
//! 4. The launcher trades the code and its secret for a session. So a code alone is useless,
//!    such as one from the browser's history.
//! 5. With that, it gets a ticket whenever the player wants to play or create an account.
//!
//! Game servers also send it the sheets of characters, see `publishing`. Players sign in on the
//! site itself to choose what happens to those, see `account`.
//!
//! It only finds out who someone is. Which accounts are theirs is up to the game servers.

mod account;
pub mod characters;
pub mod keys;
pub mod logins;
pub mod moderation;
pub mod oauth;
mod pages;
mod publishing;
mod reach;
pub mod registering;
pub mod servers;
pub mod sessions;

use std::{collections::HashSet, sync::Arc, time::SystemTime};

use anyhow::Result;
use atproto_identity::validation::is_valid_handle;
use axum::{
    Form, Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use gromnie_server_core::tickets::{Ticket, TicketKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{
    characters::Characters,
    logins::{Logins, Player, Request, Started},
    oauth::{SignIn, Signed},
    servers::{Server, Servers},
    sessions::Sessions,
};

/// How long someone can log in to the game with a ticket. The client starts in between.
const TICKET_SECONDS: u64 = 120;

/// How many characters the page of a server lists.
const MAX_LISTED: u32 = 500;

/// It ties a login to the browser that it began in, so that nobody can make someone else
/// finish theirs. Browsers only take this name for the whole host, over HTTPS.
const COOKIE: &str = "__Host-login";

pub struct App<S: SignIn> {
    /// The public name of this service.
    pub host: String,
    pub sign_in: S,
    pub servers: Servers,
    /// Whether servers can also have private addresses, for trying this on one computer.
    pub allow_private: bool,
    /// How many servers can be asked at once if they're at their addresses.
    pub challenges: Semaphore,
    pub ticket_key: TicketKey,
    /// What `/client-metadata.json` says.
    pub metadata: Value,
    pub logins: Logins<S::Flow>,
    /// Of launchers.
    pub sessions: Sessions,
    /// Of browsers. They can't get tickets, and launchers can't change what's public.
    pub visits: Sessions,
    pub characters: Characters,
    /// The DIDs of those who can hide things from this site.
    pub moderators: HashSet<String>,
}

pub(crate) type Shared<S> = State<Arc<App<S>>>;

pub fn router<S: SignIn>(app: App<S>) -> Router {
    Router::new()
        .route("/", get(home::<S>))
        .route(
            "/servers",
            get(servers::<S>).post(registering::register::<S>),
        )
        .route("/servers/{server}", get(server::<S>))
        .route("/servers/{server}/did.json", get(publishing::document::<S>))
        .route(
            "/servers/{server}/characters/{name}",
            get(publishing::character::<S>),
        )
        .route(
            gromnie_server_sheets::PATH,
            post(publishing::take::<S>).layer(DefaultBodyLimit::max(publishing::MAX_BYTES)),
        )
        .route(
            gromnie_server_sheets::REPORTS_PATH,
            post(publishing::take_report::<S>).layer(DefaultBodyLimit::max(publishing::MAX_BYTES)),
        )
        .route("/client-metadata.json", get(metadata::<S>))
        .route("/sign-in", get(ask).post(begin::<S>))
        .route("/callback", get(callback::<S>))
        .route(
            account::PATH,
            get(account::show::<S>).post(account::save::<S>),
        )
        .route(
            "/account/characters/{server}/{id}",
            get(account::character::<S>),
        )
        .route("/account/delete", post(account::delete::<S>))
        .route("/account/sign-out", post(account::sign_out::<S>))
        .route(
            moderation::PATH,
            get(moderation::show::<S>).post(moderation::change::<S>),
        )
        .route("/session", post(session::<S>).delete(log_out::<S>))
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

pub(crate) fn error(status: StatusCode, text: &str) -> Response {
    (status, Html(pages::error(text))).into_response()
}

/// What's known about a server.
fn numbers<S: SignIn>(app: &App<S>, server: &Server) -> Result<pages::Numbers> {
    let report = app.characters.report(&server.id)?;
    Ok(pages::Numbers {
        accounts: report.and_then(|it| it.accounts),
        characters: app.characters.count_public(&server.id)?,
        heard: report.map(|it| publishing::day(it.snapshot)),
    })
}

async fn home<S: SignIn>(State(app): Shared<S>, headers: HeaderMap) -> Response {
    let servers = app.servers.all_shown().and_then(|servers| {
        let servers = servers.into_iter();
        let numbered = servers.map(|it| numbers(&app, &it).map(|numbers| (it, numbers)));
        numbered.collect::<Result<Vec<_>>>()
    });
    let shown = servers.and_then(|servers| {
        let visitor = account::card(&app, &headers)?;
        let key = app.ticket_key.public();
        Ok(pages::home(&servers, &key, visitor.as_ref()))
    });
    match shown {
        Ok(page) => Html(page).into_response(),
        Err(err) => broken_page("show the start page", &err),
    }
}

/// A page about a server, with its public characters.
async fn server<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let server = match app.servers.find_shown(&id) {
        Ok(Some(server)) => server,
        Ok(None) => return error(StatusCode::NOT_FOUND, "There's no such server here."),
        Err(err) => return broken_page("find a server", &err),
    };
    let page = || {
        let characters = app.characters.list_public(&id, MAX_LISTED)?;
        let numbers = numbers(&app, &server)?;
        let did = server.did(&app.host);
        let can_hide = moderation::is_moderator(&app, &headers)?;
        anyhow::Ok(pages::server(
            &server,
            &did,
            &numbers,
            &characters,
            can_hide,
        ))
    };
    match page() {
        Ok(page) => Html(page).into_response(),
        Err(err) => broken_page("show a server", &err),
    }
}

async fn servers<S: SignIn>(State(app): Shared<S>) -> Response {
    match app.servers.all_shown() {
        Ok(servers) => {
            let listed = servers.iter().map(|it| Listed::new(it, &app.host));
            Json(listed.collect::<Vec<_>>()).into_response()
        }
        Err(err) => broken("list the servers", &err),
    }
}

/// A server as programs see it.
#[derive(Serialize)]
pub(crate) struct Listed<'a> {
    did: String,
    #[serde(flatten)]
    server: &'a Server,
}

impl<'a> Listed<'a> {
    pub(crate) fn new(server: &'a Server, host: &str) -> Self {
        let did = server.did(host);
        Self { did, server }
    }
}

async fn metadata<S: SignIn>(State(app): Shared<S>) -> Json<Value> {
    Json(app.metadata.clone())
}

/// What a launcher wants, or nothing if someone signs in on the site itself.
#[derive(Deserialize)]
struct Asked {
    port: Option<u16>,
    challenge: Option<String>,
    #[serde(default)]
    elsewhere: bool,
}

impl Asked {
    /// Fails with why it makes no sense.
    fn check(self) -> Result<Option<Request>, &'static str> {
        if self.port.is_none() && self.challenge.is_none() {
            return Ok(None);
        }
        let request = Request {
            port: self.port.unwrap_or_default(),
            challenge: self.challenge.unwrap_or_default(),
            elsewhere: self.elsewhere,
        };
        request.check()?;
        Ok(Some(request))
    }
}

async fn ask(Query(asked): Query<Asked>) -> Response {
    match asked.check() {
        Ok(request) => Html(pages::sign_in(request.as_ref(), "", true, None)).into_response(),
        Err(why) => error(StatusCode::BAD_REQUEST, why),
    }
}

#[derive(Deserialize)]
struct Begin {
    handle: String,
    // Not flattened, as numbers don't work in forms then.
    port: Option<u16>,
    challenge: Option<String>,
    #[serde(default)]
    elsewhere: bool,
    /// Whether their characters may be published.
    #[serde(default)]
    publish: bool,
}

async fn begin<S: SignIn>(State(app): Shared<S>, Form(form): Form<Begin>) -> Response {
    let asked = Asked {
        port: form.port,
        challenge: form.challenge,
        elsewhere: form.elsewhere,
    };
    let request = match asked.check() {
        Ok(request) => request,
        Err(why) => return error(StatusCode::BAD_REQUEST, why),
    };
    let handle = form.handle.trim().trim_start_matches('@');
    let Some(_place) = app.logins.place() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Too busy. Try again soon.");
    };
    let started = match app.sign_in.begin(handle, form.publish).await {
        Ok(started) => started,
        Err(err) => {
            // It may name the player, so it isn't logged.
            drop(err);
            let why = "Couldn't reach the provider of that handle. Is it spelled right?";
            let page = pages::sign_in(request.as_ref(), handle, form.publish, Some(why));
            return (StatusCode::BAD_GATEWAY, Html(page)).into_response();
        }
    };
    let login = Started {
        request,
        // Players can also type their DID.
        handle: is_valid_handle(handle),
        flow: started.flow,
    };
    if !app.logins.start(&started.state, login) {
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
    let login = match cookie(&headers, COOKIE) {
        Some(state) if state == callback.state => app.logins.finish(state),
        _ => None,
    };
    let Some(login) = login else {
        let why = "This login is over, or began in another browser. Start it again.";
        return error(StatusCode::BAD_REQUEST, why);
    };
    let Started {
        request,
        handle,
        flow,
    } = login;
    let launcher = |port: u16, query: &str| {
        Redirect::to(&format!("http://127.0.0.1:{port}/?{query}")).into_response()
    };
    let failed = |why: &str| match &request {
        Some(request) if !request.elsewhere => launcher(request.port, &format!("error={why}")),
        Some(_) => {
            let why = "You weren't signed in. Open the link again to try once more.";
            error(StatusCode::BAD_REQUEST, why)
        }
        None => (StatusCode::BAD_REQUEST, Html(pages::not_signed_in())).into_response(),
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
        Ok(Signed { did, grant }) => {
            if let Err(err) = publishing::replace_grant(&app, &did, grant).await {
                eprintln!("couldn't change a grant: {err}");
                return failed("failed");
            }
            let Some(request) = request.clone() else {
                return account::enter(&app, &did, handle);
            };
            let (port, elsewhere) = (request.port, request.elsewhere);
            let code = app.logins.make_code(Player { did, handle }, request);
            if elsewhere {
                Html(pages::code(&code)).into_response()
            } else {
                launcher(port, &format!("code={code}"))
            }
        }
        Err(err) => {
            eprintln!("a sign-in failed: {}", oauth::kind(&err));
            failed("failed")
        }
    }
}

pub(crate) fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(header::COOKIE).iter();
    let mut all = all
        .filter_map(|it| it.to_str().ok())
        .flat_map(|it| it.split("; "));
    all.find_map(|it| it.strip_prefix(name)?.strip_prefix('='))
}

#[derive(Deserialize)]
struct Trade {
    code: String,
    secret: String,
}

#[derive(Serialize)]
struct Session {
    session: String,
    did: String,
    /// `None` if they signed in without it.
    handle: Option<String>,
}

pub(crate) fn refuse(status: StatusCode, why: &str) -> Response {
    (status, Json(json!({"error": why}))).into_response()
}

pub(crate) fn broken(what: &str, err: &impl std::fmt::Display) -> Response {
    eprintln!("couldn't {what}: {err}");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, "something is broken")
}

/// The same for browsers.
pub(crate) fn broken_page(what: &str, err: &impl std::fmt::Display) -> Response {
    eprintln!("couldn't {what}: {err}");
    error(StatusCode::INTERNAL_SERVER_ERROR, "Something is broken.")
}

async fn session<S: SignIn>(State(app): Shared<S>, Json(trade): Json<Trade>) -> Response {
    let Some(Player { did, handle }) = app.logins.trade(&trade.code, &trade.secret) else {
        let why = "the code is wrong, was used before, or is too old";
        return refuse(StatusCode::BAD_REQUEST, why);
    };
    match app.sessions.start(&did) {
        Ok(session) => Json(Session {
            session,
            did,
            handle,
        })
        .into_response(),
        Err(err) => broken("start a session", &err),
    }
}

/// What the launcher got from `/session`.
fn token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ")
}

async fn log_out<S: SignIn>(State(app): Shared<S>, headers: HeaderMap) -> Response {
    match app.sessions.end(token(&headers).unwrap_or_default()) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => broken("end a session", &err),
    }
}

#[derive(Deserialize)]
struct Wanted {
    /// The DID of a server, its `id` or its address.
    server: String,
    account: String,
    /// Whether to create the account, and not to play on it.
    #[serde(default)]
    create: bool,
}

#[derive(Serialize)]
struct Given<'a> {
    ticket: String,
    server: Listed<'a>,
}

async fn ticket<S: SignIn>(
    State(app): Shared<S>,
    headers: HeaderMap,
    Json(wanted): Json<Wanted>,
) -> Response {
    let did = match app.sessions.find(token(&headers).unwrap_or_default()) {
        Ok(Some(did)) => did,
        Ok(None) => return refuse(StatusCode::UNAUTHORIZED, "sign in again"),
        Err(err) => return broken("find a session", &err),
    };
    let server = match app.servers.find_typed(&app.host, &wanted.server) {
        Ok(Ok(server)) => server,
        Ok(Err(why)) => return refuse(StatusCode::NOT_FOUND, why),
        Err(err) => return broken("find a server", &err),
    };
    let account = &wanted.account;
    if account.is_empty() || account.len() > 255 || account.contains(char::is_control) {
        return refuse(StatusCode::BAD_REQUEST, "that can't be an account's name");
    }
    let make = || {
        let now = SystemTime::UNIX_EPOCH.elapsed();
        let expires = now.map_err(|err| err.to_string())?.as_secs() + TICKET_SECONDS;
        let mut ticket = Ticket::new(&server.ticket_name(&app.host), account, &did, expires)?;
        if wanted.create {
            ticket = ticket.creating();
        }
        app.ticket_key.sign(&ticket)
    };
    if let Err(err) = app.servers.add_player(&server, &did) {
        return broken("keep who plays there", &err);
    }
    match make() {
        Ok(ticket) => {
            let server = Listed::new(&server, &app.host);
            Json(Given { ticket, server }).into_response()
        }
        Err(err) => broken("make a ticket", &err),
    }
}
