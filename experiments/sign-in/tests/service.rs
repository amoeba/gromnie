//! The whole way from a launcher's request to its ticket, with a provider that isn't real.

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Arc, Mutex},
    task::{Context, Waker},
};

use anyhow::{Result, bail};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use base64ct::{Base64UrlUnpadded, Encoding};
use gromnie_server_core::{
    sheets::{self, Sheet},
    skills::Advancement,
    tickets::TicketKey,
};
use gromnie_server_sheets::{Key, Submission};
use gromnie_sign_in::{
    App,
    characters::Characters,
    keys::Keys,
    logins::{Logins, MAX_BUSY},
    oauth::{Access, Atproto, Grant, NotRenewed, SignIn, Signed, Started},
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
#[derive(Default)]
struct Fake(Arc<Mutex<Vec<(String, Value)>>>, Arc<Mutex<Vec<String>>>);

/// Each works once, and the next one has one more letter.
fn grant(refresh_token: &str) -> Grant {
    Grant {
        refresh_token: refresh_token.into(),
        dpop_key: "key".into(),
    }
}

impl SignIn for Fake {
    type Flow = (String, bool);

    async fn begin(&self, handle: &str, publish: bool) -> Result<Started<Self::Flow>> {
        if !handle.to_lowercase().ends_with("bob.example.org") {
            bail!("nobody");
        }
        Ok(Started {
            state: match handle.strip_suffix(".bob.example.org") {
                Some(state) => state.into(),
                None => "state".into(),
            },
            page: "https://provider.example.org/authorize".into(),
            flow: (DID.into(), publish),
        })
    }

    async fn finish(
        &self,
        (did, publish): Self::Flow,
        code: &str,
        _: Option<&str>,
    ) -> Result<Signed> {
        if code == "slow" {
            SLOW.acquire().await?.forget();
        } else if code != "good" {
            bail!("a wrong code");
        }
        Ok(Signed {
            did,
            grant: publish.then(|| grant("a")),
        })
    }

    async fn renew(&self, did: &str, old: &Grant) -> Result<(Grant, Access), NotRenewed> {
        assert_eq!(did, DID);
        if old.refresh_token.len() > 2 {
            return Err(NotRenewed::Over);
        }
        let access = Access {
            did: did.into(),
            pds: String::new(),
            token: String::new(),
            dpop_key: String::new(),
        };
        Ok((grant(&format!("{}a", old.refresh_token)), access))
    }

    async fn end(&self, did: &str, grant: &Grant) {
        assert_eq!(did, DID);
        self.1.lock().unwrap().push(grant.refresh_token.clone());
    }

    async fn write(&self, access: &Access, rkey: &str, record: Value) -> Result<String> {
        self.0.lock().unwrap().push((rkey.into(), record));
        Ok(format!("at://{}/{rkey}", access.did))
    }
}

fn service() -> Router {
    let key = Key::generate().unwrap();
    service_with(&key, Fake::default())
}

fn service_with(key: &Key, sign_in: Fake) -> Router {
    let list = json!([{
        "id": "here", "name": "<Here>", "host": "play.example.org", "port": 9000,
        "record_key": key.public().unwrap().to_string(),
    }]);
    let app = App {
        host: "site.example.org".into(),
        sign_in,
        servers: servers::read(&list.to_string()).unwrap(),
        ticket_key: TicketKey::generate().unwrap(),
        metadata: json!({}),
        logins: Logins::default(),
        sessions: Sessions::in_memory().unwrap(),
        characters: Characters::in_memory().unwrap(),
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
    let page = get(&service, &path, "").await.body;
    let publish = r#"<input type="checkbox" name="publish" value="true" checked>"#;
    assert!(page.contains(publish), "the default: {page}");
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
    assert!(list[0].get("record_key").is_none(), "older launchers");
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

    let service = Atproto::new("example.org", first.client, HashSet::new()).unwrap();
    let metadata = service.metadata().unwrap();
    assert_eq!(
        metadata["client_id"],
        "https://example.org/client-metadata.json"
    );
    let key = &metadata["jwks"]["keys"][0];
    assert!(key["x"].is_string() && key.get("d").is_none(), "{key}");
}

const HERE: &str = "did:web:site.example.org:servers:here";

fn sheet(level: u32) -> Sheet {
    Sheet {
        character_id: 7,
        name: "Bob <b>".into(),
        level,
        heritage: "Gharu'ndim".into(),
        gender: "Male".into(),
        title: Some("War Mage".into()),
        attributes: vec![sheets::Value {
            name: "Strength".into(),
            value: 61,
        }],
        vitals: vec![],
        skills: vec![sheets::Skill {
            name: "Run".into(),
            value: 83,
            advancement: Advancement::Trained,
        }],
    }
}

fn now() -> u64 {
    std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_secs()
}

async fn submit(service: &Router, key: &Key, level: u32, snapshot: u64) -> StatusCode {
    let submission = Submission::sign(sheet(level), DID, HERE, snapshot, key).unwrap();
    let request = Request::post("/characters").header(header::CONTENT_TYPE, "application/json");
    let body = serde_json::to_string(&submission).unwrap();
    send(service, request.body(Body::from(body)).unwrap())
        .await
        .status
}

/// Bob signs in, and lets the service publish his characters.
async fn allow(service: &Router) {
    let form = format!("{}&publish=true&handle=bob.example.org", query());
    begin_with(service, form).await;
    let callback = "/callback?state=state&code=good";
    let back = get(service, callback, "__Host-login=state").await;
    assert!(back.headers["location"].contains("code="));
}

const PAGE: &str = "/servers/here/characters/bob%20%3Cb%3E";

#[tokio::test]
async fn a_sheet_is_published_if_the_player_allowed_it() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let written = fake.0.clone();
    let service = service_with(&key, fake);

    sign_in(&service, "bob.example.org").await;
    assert_eq!(
        submit(&service, &key, 1, now()).await,
        StatusCode::NO_CONTENT
    );
    assert!(
        written.lock().unwrap().is_empty(),
        "signing in isn't enough"
    );
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);

    allow(&service).await;
    let first = now() - 50;
    assert_eq!(
        submit(&service, &key, 42, first).await,
        StatusCode::NO_CONTENT
    );
    {
        let written = written.lock().unwrap();
        let [(rkey, record)] = &written[..] else {
            panic!("{written:?}");
        };
        assert_eq!(rkey, &format!("{HERE}:7"));
        assert_eq!(record["level"], 42);
    }
    let page = get(&service, PAGE, "").await;
    assert_eq!(page.status, StatusCode::OK);
    for text in [
        "Level 42 Male Gharu&#39;ndim",
        "Bob &lt;b&gt;",
        "War Mage",
        "Strength",
        "83",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(!page.body.contains("<b>"));

    // Anyone can send one again, as they're public. That must not use up the grant, or bring
    // back a record that the player deleted.
    for (level, snapshot) in [(41, first - 10), (42, first), (42, first)] {
        let again = submit(&service, &key, level, snapshot).await;
        assert_eq!(again, StatusCode::NO_CONTENT);
        assert_eq!(written.lock().unwrap().len(), 1);
    }
    // The grant changed each time, and is over after the second.
    for (level, expected) in [(1, 2), (2, 2), (3, 2)] {
        submit(&service, &key, level, first + u64::from(level)).await;
        assert_eq!(written.lock().unwrap().len(), expected, "{level}");
    }
}

/// The last answer counts.
#[tokio::test]
async fn signing_in_without_allowing_it_ends_the_grant() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let (written, ended) = (fake.0.clone(), fake.1.clone());
    let service = service_with(&key, fake);
    allow(&service).await;
    // This one doesn't get that far.
    begin(&service, "bob.example.org").await;
    let refused = "/callback?state=state&error=access_denied";
    get(&service, refused, "__Host-login=state").await;
    let first = now() - 9;
    submit(&service, &key, 1, first).await;
    assert_eq!(written.lock().unwrap().len(), 1);
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);

    sign_in(&service, "bob.example.org").await;
    submit(&service, &key, 2, now()).await;
    assert_eq!(written.lock().unwrap().len(), 1);
    assert_eq!(*ended.lock().unwrap(), ["aa"], "the provider hears of it");
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);

    // If they change their mind again, that doesn't bring back old ones.
    allow(&service).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
    submit(&service, &key, 1, first).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
    submit(&service, &key, 3, now()).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);
}

#[tokio::test]
async fn only_sheets_that_the_server_signed_now_are_taken() {
    let key = Key::generate().unwrap();
    let service = service_with(&key, Fake::default());
    allow(&service).await;
    let other = Key::generate().unwrap();
    assert_eq!(
        submit(&service, &other, 1, now()).await,
        StatusCode::FORBIDDEN
    );
    let ahead = submit(&service, &key, 1, now() + 3600).await;
    assert_eq!(ahead, StatusCode::BAD_REQUEST, "nothing could replace it");
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
}

/// Anyone can check who signed a record.
#[tokio::test]
async fn the_servers_have_did_documents() {
    let key = Key::generate().unwrap();
    let service = service_with(&key, Fake::default());
    let document = get(&service, "/servers/here/did.json", "").await;
    let document: Value = serde_json::from_str(&document.body).unwrap();
    assert_eq!(document["id"], HERE);
    let method = &document["verificationMethod"][0];
    assert_eq!(method["id"], format!("{HERE}#ac"));
    let public = key.public().unwrap().to_string();
    assert_eq!(method["publicKeyMultibase"], public);
    let missing = get(&service, "/servers/there/did.json", "").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}
