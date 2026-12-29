//! The whole way from a launcher's request to its ticket, with a provider that isn't real.

use std::{
    collections::HashMap,
    future::Future,
    task::{Context, Waker},
};

use anyhow::{Result, bail};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use base64ct::{Base64UrlUnpadded, Encoding};
use gromnie_server_core::tickets::TicketKey;
use gromnie_sign_in::{
    App,
    keys::Keys,
    logins::{Logins, MAX_BUSY},
    oauth::{Atproto, SignIn, Started},
    router, servers,
    sessions::Sessions,
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tower::ServiceExt;

const SECRET: &str = "the launcher's secret";
const DID: &str = "did:web:bob.example.org";

/// Logins with the code "slow" wait for one of these.
static SLOW: Semaphore = Semaphore::const_new(0);

/// Everyone is bob, if their code is "good".
struct Fake;

impl SignIn for Fake {
    type Flow = String;

    async fn begin(&self, handle: &str) -> Result<Started<String>> {
        if !handle.to_lowercase().ends_with("bob.example.org") {
            bail!("nobody");
        }
        Ok(Started {
            state: match handle.strip_suffix(".bob.example.org") {
                Some(state) => state.into(),
                None => "state".into(),
            },
            page: "https://provider.example.org/authorize".into(),
            flow: DID.into(),
        })
    }

    async fn finish(&self, did: String, code: &str, _: Option<&str>) -> Result<String> {
        if code == "slow" {
            SLOW.acquire().await?.forget();
        } else if code != "good" {
            bail!("a wrong code");
        }
        Ok(did)
    }
}

fn service() -> Router {
    let list = r#"[{"id": "here", "name": "<Here>", "host": "play.example.org", "port": 9000}]"#;
    let app = App {
        sign_in: Fake,
        servers: servers::read(list).unwrap(),
        ticket_key: TicketKey::generate().unwrap(),
        metadata: json!({}),
        logins: Logins::default(),
        sessions: Sessions::in_memory().unwrap(),
    };
    router(app)
}

struct Answer {
    status: StatusCode,
    headers: HashMap<String, String>,
    body: String,
}

async fn send(service: &Router, request: Request<Body>) -> Answer {
    let answer = service.clone().oneshot(request).await.unwrap();
    let headers = answer.headers().iter();
    let headers = headers.map(|(name, value)| (name.to_string(), value.to_str().unwrap().into()));
    Answer {
        status: answer.status(),
        headers: headers.collect(),
        body: String::from_utf8(
            answer
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .into(),
        )
        .unwrap(),
    }
}

async fn get(service: &Router, path: &str, cookie: &str) -> Answer {
    let request = Request::get(path).header(header::COOKIE, cookie);
    send(service, request.body(Body::empty()).unwrap()).await
}

fn query() -> String {
    let challenge = Base64UrlUnpadded::encode_string(&Sha256::digest(SECRET));
    format!("port=5555&challenge={challenge}")
}

async fn begin_with(service: &Router, form: String) -> Answer {
    let kind = "application/x-www-form-urlencoded";
    let request = Request::post("/sign-in").header(header::CONTENT_TYPE, kind);
    send(service, request.body(Body::from(form)).unwrap()).await
}

async fn begin(service: &Router, handle: &str) -> Answer {
    begin_with(service, format!("{}&handle={handle}", query())).await
}

async fn trade(service: &Router, code: &str) -> Answer {
    let trade = json!({"code": code, "secret": SECRET}).to_string();
    let request = Request::post("/session").header(header::CONTENT_TYPE, "application/json");
    send(service, request.body(Body::from(trade)).unwrap()).await
}

/// Sign in, and return what the launcher gets.
async fn sign_in(service: &Router, handle: &str) -> Value {
    let page = begin(service, handle).await;
    assert_eq!(page.status, StatusCode::SEE_OTHER, "{}", page.body);
    let callback = "/callback?state=state&code=good";
    let back = get(service, callback, "__Host-login=state").await;
    let code = back.headers["location"].strip_prefix("http://127.0.0.1:5555/?code=");
    let answer = trade(service, code.unwrap()).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    serde_json::from_str(&answer.body).unwrap()
}

async fn ask_ticket(service: &Router, session: &str, wanted: Value) -> Answer {
    let request = Request::post("/ticket")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {session}"));
    send(
        service,
        request.body(Body::from(wanted.to_string())).unwrap(),
    )
    .await
}

#[tokio::test]
async fn a_launcher_gets_a_session_for_whoever_signed_in() {
    let service = service();
    let page = get(&service, &format!("/sign-in?{}", query()), "").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.headers["content-security-policy"].contains("default-src 'none'"));

    let page = begin(&service, "%20@bob.example.org").await;
    assert_eq!(page.status, StatusCode::SEE_OTHER);
    let provider = "https://provider.example.org/authorize";
    assert_eq!(page.headers["location"], provider);
    let cookie = page.headers["set-cookie"].split(';').next().unwrap();
    assert_eq!(cookie, "__Host-login=state");

    let callback = "/callback?state=state&code=good";
    let cookies = format!("other=1; {cookie}");
    let back = get(&service, callback, &cookies).await;
    let location = &back.headers["location"];
    let code = location.strip_prefix("http://127.0.0.1:5555/?code=");
    let answer = trade(&service, code.unwrap()).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(answer["did"], DID);
    assert_eq!(answer["handle"], "bob.example.org");

    assert_eq!(
        trade(&service, code.unwrap()).await.status,
        StatusCode::BAD_REQUEST
    );
    let again = get(&service, callback, &cookies).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
}

/// Without the browser, for any account on any server.
#[tokio::test]
async fn a_session_gets_tickets_until_the_player_logs_out() {
    let service = service();
    let session = sign_in(&service, "bob.example.org").await["session"].clone();
    let session = session.as_str().unwrap();
    for (account, create) in [("a", true), ("a", false), ("B\"ob", false)] {
        let wanted = json!({"server": "here", "account": account, "create": create});
        let answer = ask_ticket(&service, session, wanted).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(answer["server"]["host"], "play.example.org");
        assert_eq!(answer["server"]["port"], 9000);
        let ticket = Base64UrlUnpadded::decode_vec(answer["ticket"].as_str().unwrap()).unwrap();
        assert_eq!(ticket[1], u8::from(create));
        let length = account.len() as u8;
        let account = [&[length], account.as_bytes()].concat();
        let names = [&b"\x04here"[..], &account, b"\x17", DID.as_bytes()].concat();
        assert!(ticket.windows(names.len()).any(|part| part == names));
    }

    for (server, account, status) in [
        ("there", "a", StatusCode::NOT_FOUND),
        ("here", "", StatusCode::BAD_REQUEST),
        ("here", "a\nb", StatusCode::BAD_REQUEST),
        ("here", &"a".repeat(256), StatusCode::BAD_REQUEST),
    ] {
        let wanted = json!({"server": server, "account": account});
        let answer = ask_ticket(&service, session, wanted).await;
        assert_eq!(answer.status, status, "{}", answer.body);
    }
    let wanted = json!({"server": "here", "account": "a"});
    let guess = ask_ticket(&service, "guess", wanted.clone()).await;
    assert_eq!(guess.status, StatusCode::UNAUTHORIZED);

    let request = Request::delete("/session");
    let request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    let answer = send(&service, request.body(Body::empty()).unwrap()).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let answer = ask_ticket(&service, session, wanted).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
}

/// The browser can't get back to the launcher from there.
#[tokio::test]
async fn on_another_computer_the_page_shows_a_code() {
    let service = service();
    let box_of = |page: &str| {
        let start = page.find(r#"<input type="checkbox" name="elsewhere" value="true""#);
        let rest = &page[start.expect(page)..];
        rest[..rest.find('>').unwrap()].contains("checked")
    };
    let path = format!("/sign-in?{}", query());
    assert!(!box_of(&get(&service, &path, "").await.body));
    let path = format!("{path}&elsewhere=true");
    assert!(box_of(&get(&service, &path, "").await.body));

    let begin = async || {
        let form = format!("{}&elsewhere=true&handle=bob.example.org", query());
        let page = begin_with(&service, form).await;
        assert_eq!(page.status, StatusCode::SEE_OTHER, "{}", page.body);
    };
    begin().await;
    let good = "/callback?state=state&code=good";
    let page = get(&service, good, "__Host-login=state").await;
    assert_eq!(page.status, StatusCode::OK);
    let code = page.body.split("<output>").nth(1).unwrap();
    let code = code.split("</output>").next().unwrap();
    assert_eq!(code.len(), 9, "{code}");
    // However they type it.
    let typed = format!(" {} ", code.to_lowercase().replace('-', " "));
    assert_eq!(trade(&service, &typed).await.status, StatusCode::OK);
    assert_eq!(trade(&service, code).await.status, StatusCode::BAD_REQUEST);

    begin().await;
    let refused = "/callback?state=state&error=access_denied";
    let page = get(&service, refused, "__Host-login=state").await;
    assert_eq!(page.status, StatusCode::BAD_REQUEST);
    assert!(page.body.contains("Open the link again"), "{}", page.body);
}

#[tokio::test]
async fn handles_can_be_typed_in_several_ways() {
    let service = service();
    for handle in [
        "bob.example.org",
        "@Bob.example.org",
        "at://bob.example.org",
    ] {
        let player = sign_in(&service, handle).await;
        assert_eq!(player["handle"], "bob.example.org", "{handle}");
    }
    let player = sign_in(&service, DID).await;
    assert_eq!(player["handle"], Value::Null);
    assert_eq!(player["did"], DID);
}

/// Someone could send a player the link to finish their login.
#[tokio::test]
async fn a_login_ends_in_the_browser_that_it_began_in() {
    let service = service();
    begin(&service, "bob.example.org").await;
    for cookie in ["", "__Host-login=other", "x__Host-login=state"] {
        let back = get(&service, "/callback?state=state&code=good", cookie).await;
        assert_eq!(back.status, StatusCode::BAD_REQUEST, "{cookie}");
    }
    let empty = get(&service, "/callback?code=good", "__Host-login=").await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_launcher_hears_that_it_did_not_work() {
    for (callback, error) in [
        ("error=access_denied", "refused"),
        ("error=server_error", "failed"),
        ("", "failed"),
        ("code=wrong", "failed"),
    ] {
        let service = service();
        begin(&service, "bob.example.org").await;
        let path = format!("/callback?state=state&{callback}");
        let back = get(&service, &path, "__Host-login=state").await;
        let expected = format!("http://127.0.0.1:5555/?error={error}");
        assert_eq!(back.headers["location"], expected);
    }
}

/// A provider could answer slowly, and to many of these at once.
#[tokio::test]
async fn only_so_many_finish_at_once() {
    let service = service();
    for n in 0..=MAX_BUSY {
        let page = begin(&service, &format!("{n}.bob.example.org")).await;
        assert_eq!(page.status, StatusCode::SEE_OTHER);
    }
    let finish = async |n: usize| {
        let path = format!("/callback?state={n}&code=slow");
        let cookie = format!("__Host-login={n}");
        get(&service, &path, &cookie).await.status
    };
    let mut slow: Vec<_> = (0..MAX_BUSY).map(|n| Box::pin(finish(n))).collect();
    for finish in &mut slow {
        let waiting = finish
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        assert!(waiting.is_pending());
    }
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    assert_eq!(finish(MAX_BUSY).await, busy);
    SLOW.add_permits(MAX_BUSY + 1);
    for finish in slow {
        assert_eq!(finish.await, StatusCode::SEE_OTHER);
    }
    assert_eq!(finish(MAX_BUSY).await, StatusCode::SEE_OTHER, "reloaded");
}

#[tokio::test]
async fn a_wrong_handle_can_be_corrected() {
    let service = service();
    let page = begin(&service, "%3Cbob%3E").await;
    assert_eq!(page.status, StatusCode::BAD_GATEWAY);
    assert!(page.body.contains("value=\"&lt;bob&gt;\""));
    assert!(page.body.contains("spelled right"));
}

#[tokio::test]
async fn the_site_lists_the_servers() {
    let service = service();
    let list = get(&service, "/servers", "").await;
    let list: Value = serde_json::from_str(&list.body).unwrap();
    assert_eq!(list[0]["id"], "here");
    let home = get(&service, "/", "").await;
    assert!(home.body.contains("&lt;Here&gt;") && !home.body.contains("<Here>"));
}

#[tokio::test]
async fn keys_stay_the_same_and_private() {
    let dir = std::env::temp_dir().join(format!("sign-in-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("keys.json");
    let first = Keys::open(&path).unwrap();
    let again = Keys::open(&path).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(first.tickets.public(), again.tickets.public());
    assert_eq!(mode & 0o777, 0o600);

    let service = Atproto::new("example.org", first.client).unwrap();
    let metadata = service.metadata().unwrap();
    assert_eq!(
        metadata["client_id"],
        "https://example.org/client-metadata.json"
    );
    let key = &metadata["jwks"]["keys"][0];
    assert!(key["x"].is_string() && key.get("d").is_none(), "{key}");
}
