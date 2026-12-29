//! The whole way from a launcher's request to its ticket, with a provider that isn't real.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
    task::{Context, Waker},
};

use anyhow::{Result, bail, ensure};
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
use gromnie_server_sheets::{Key, Registration, Report, Submission};
use gromnie_sign_in::{
    App,
    characters::{Characters, Place},
    keys::Keys,
    logins::{Logins, MAX_BUSY},
    oauth::{Access, Atproto, Grant, NotRenewed, SignIn, Signed, Started},
    registering::MAX_CHALLENGES,
    router,
    servers::{self, Servers},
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
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Provider>>);

struct Provider {
    records: HashMap<(Place, String), Value>,
    /// How often it wrote one.
    writes: usize,
    /// The grants that it heard aren't needed anymore.
    ended: Vec<String>,
    /// How often a grant can be renewed.
    renewals: usize,
    has_private_storage: bool,
    is_down: bool,
}

impl Default for Provider {
    fn default() -> Self {
        Self {
            records: HashMap::new(),
            writes: 0,
            ended: vec![],
            renewals: 100,
            has_private_storage: true,
            is_down: false,
        }
    }
}

impl Provider {
    fn check(&self, place: Place) -> Result<()> {
        ensure!(!self.is_down, "it's down");
        ensure!(
            place != Place::Private || self.has_private_storage,
            "the grant isn't for that"
        );
        Ok(())
    }
}

impl Fake {
    fn lock(&self) -> MutexGuard<'_, Provider> {
        self.0.lock().unwrap()
    }

    /// The level of bob's character in each place.
    fn levels(&self) -> [Option<u64>; 2] {
        let provider = self.lock();
        [Place::Public, Place::Private].map(|place| {
            let record = provider.records.get(&(place, format!("{HERE}:7")))?;
            record["level"].as_u64()
        })
    }
}

/// Each works once, and the next one has one more letter.
fn grant(refresh_token: &str) -> Grant {
    Grant {
        refresh_token: refresh_token.into(),
        dpop_key: "key".into(),
        private: true,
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
            grant: publish.then(|| Grant {
                private: self.lock().has_private_storage,
                ..grant("a")
            }),
        })
    }

    async fn renew(&self, did: &str, old: &Grant) -> Result<(Grant, Access), NotRenewed> {
        assert_eq!(did, DID);
        if old.refresh_token.len() > self.lock().renewals {
            return Err(NotRenewed::Over);
        }
        let access = Access {
            did: did.into(),
            pds: String::new(),
            token: String::new(),
            dpop_key: String::new(),
        };
        let next = Grant {
            refresh_token: format!("{}a", old.refresh_token),
            ..old.clone()
        };
        Ok((next, access))
    }

    async fn end(&self, did: &str, grant: &Grant) {
        assert_eq!(did, DID);
        self.lock().ended.push(grant.refresh_token.clone());
    }

    async fn write(&self, access: &Access, place: Place, rkey: &str, record: &Value) -> Result<()> {
        assert_eq!(access.did, DID);
        let mut provider = self.lock();
        provider.check(place)?;
        provider.writes += 1;
        provider
            .records
            .insert((place, rkey.into()), record.clone());
        Ok(())
    }

    async fn delete(&self, access: &Access, place: Place, rkey: &str) -> Result<()> {
        assert_eq!(access.did, DID);
        let mut provider = self.lock();
        provider.check(place)?;
        provider.records.remove(&(place, rkey.into()));
        Ok(())
    }
}

fn service() -> Router {
    let key = Key::generate().unwrap();
    service_with(&key, Fake::default())
}

fn service_with(key: &Key, sign_in: Fake) -> Router {
    moderated_by(&[], key, sign_in)
}

fn moderated_by(moderators: &[&str], key: &Key, sign_in: Fake) -> Router {
    let list = json!([{
        "id": "here", "name": "<Here>", "host": "play.example.org", "port": 9000,
        "record_key": key.public().unwrap().to_string(),
    }]);
    let app = App {
        host: "site.example.org".into(),
        sign_in,
        servers: Servers::in_memory(servers::read(&list.to_string()).unwrap()).unwrap(),
        allow_private: true,
        challenges: Semaphore::new(MAX_CHALLENGES),
        ticket_key: TicketKey::generate().unwrap(),
        metadata: json!({}),
        logins: Logins::default(),
        sessions: Sessions::in_memory().unwrap(),
        visits: Sessions::in_memory().unwrap(),
        characters: Characters::in_memory().unwrap(),
        moderators: moderators.iter().map(|it| (*it).into()).collect(),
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

    let service = Atproto::new("example.org", first.client).unwrap();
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
    submit_sheet(service, key, sheet(level), snapshot).await
}

async fn submit_sheet(service: &Router, key: &Key, sheet: Sheet, snapshot: u64) -> StatusCode {
    let submission = Submission::sign(sheet, DID, HERE, snapshot, key).unwrap();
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
    fake.lock().renewals = 2;
    let service = service_with(&key, fake.clone());

    sign_in(&service, "bob.example.org").await;
    assert_eq!(
        submit(&service, &key, 1, now()).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(fake.levels(), [None, None], "signing in isn't enough");
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);

    allow(&service).await;
    let first = now() - 50;
    assert_eq!(
        submit(&service, &key, 42, first).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(fake.levels(), [Some(42), None], "public is the default");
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
        assert_eq!(fake.lock().writes, 1);
    }
    // The grant changed each time, and is over after the second.
    for (level, expected) in [(1, 2), (2, 2), (3, 2)] {
        submit(&service, &key, level, first + u64::from(level)).await;
        assert_eq!(fake.lock().writes, expected, "{level}");
    }
}

/// The last answer counts.
#[tokio::test]
async fn signing_in_without_allowing_it_ends_the_grant() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    allow(&service).await;
    // This one doesn't get that far.
    begin(&service, "bob.example.org").await;
    let refused = "/callback?state=state&error=access_denied";
    get(&service, refused, "__Host-login=state").await;
    let first = now() - 9;
    submit(&service, &key, 1, first).await;
    assert_eq!(fake.lock().writes, 1);
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);

    sign_in(&service, "bob.example.org").await;
    submit(&service, &key, 2, now()).await;
    assert_eq!(fake.lock().writes, 1);
    assert_eq!(fake.lock().ended, ["aa"], "the provider hears of it");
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

/// Send a form of this site, as a browser does.
async fn post(service: &Router, path: &str, cookie: &str, form: &str) -> Answer {
    post_from(service, path, cookie, form, Some("same-origin")).await
}

async fn post_from(
    service: &Router,
    path: &str,
    cookie: &str,
    form: &str,
    from: Option<&str>,
) -> Answer {
    let mut request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie);
    if let Some(from) = from {
        request = request.header("sec-fetch-site", from);
    }
    send(service, request.body(Body::from(form.to_owned())).unwrap()).await
}

/// Bob signs in on the site itself, without a launcher. Returns his cookie.
async fn visit(service: &Router, publish: bool) -> String {
    let form = format!("handle=bob.example.org&publish={publish}");
    let page = begin_with(service, form).await;
    assert_eq!(page.status, StatusCode::SEE_OTHER, "{}", page.body);
    let back = get(
        service,
        "/callback?state=state&code=good",
        "__Host-login=state",
    )
    .await;
    assert_eq!(back.headers["location"], "/account", "{}", back.body);
    let cookie = &back.headers["set-cookie"];
    for part in ["Secure", "HttpOnly", "SameSite=Lax", "Path=/"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    let cookie = cookie.split(';').next().unwrap();
    assert!(cookie.starts_with("__Host-visit="));
    cookie.to_owned()
}

const SHEET: &str = "/account/characters/here/7";

#[tokio::test]
async fn players_choose_where_each_character_goes() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    let page = get(&service, "/account", &bob).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("bob.example.org"), "{}", page.body);
    let first = now() - 50;
    submit(&service, &key, 1, first).await;
    let page = get(&service, "/account", &bob).await.body;
    assert!(page.contains("Bob &lt;b&gt;") && page.contains(r#"name="here/7""#));
    assert!(
        page.contains(r#"<option value="public" selected>"#),
        "{page}"
    );

    // The record moves at once, and not only with the next sheet.
    for (place, level, levels, public, own) in [
        ("private", 2, [None, Some(1)], false, true),
        ("nowhere", 3, [None, None], false, false),
        // It has nothing to publish until the next sheet.
        ("public", 4, [None, None], false, false),
        ("private", 5, [None, Some(4)], false, true),
        ("public", 6, [Some(5), None], true, true),
    ] {
        let saved = post(&service, "/account", &bob, &format!("here%2F7={place}")).await;
        assert_eq!(saved.status, StatusCode::SEE_OTHER, "{}", saved.body);
        assert_eq!(saved.headers["location"], "/account");
        assert_eq!(fake.levels(), levels, "{place}");
        let status = |shown| {
            if shown {
                StatusCode::OK
            } else {
                StatusCode::NOT_FOUND
            }
        };
        assert_eq!(
            get(&service, PAGE, "").await.status,
            status(public),
            "{place}"
        );
        assert_eq!(
            get(&service, SHEET, &bob).await.status,
            status(own),
            "{place}"
        );

        let page = get(&service, "/account", &bob).await.body;
        let waits = page.contains("uploaded when you next play");
        assert_eq!(waits, !own && place != "nowhere", "{place}");

        let next = submit(&service, &key, level, first + level as u64).await;
        assert_eq!(next, StatusCode::NO_CONTENT);
        let level = Some(u64::from(level));
        let expected = match place {
            "public" => [level, None],
            "private" => [None, level],
            _ => [None, None],
        };
        assert_eq!(fake.levels(), expected, "{place}");
    }
}

#[tokio::test]
async fn new_characters_go_where_the_player_said() {
    for (place, expected) in [
        ("public", [Some(1), None]),
        ("private", [None, Some(1)]),
        ("nowhere", [None, None]),
    ] {
        let key = Key::generate().unwrap();
        let fake = Fake::default();
        let service = service_with(&key, fake.clone());
        let bob = visit(&service, true).await;
        let saved = post(&service, "/account", &bob, &format!("new={place}")).await;
        assert_eq!(saved.headers["location"], "/account");
        submit(&service, &key, 1, now() - 9).await;
        assert_eq!(fake.levels(), expected, "{place}");
        // It's only for new ones.
        post(&service, "/account", &bob, "new=public").await;
        submit(&service, &key, 1, now()).await;
        assert_eq!(fake.levels(), expected, "{place}");
        let page = get(&service, "/account", &bob).await.body;
        assert!(page.contains("Bob &lt;b&gt;"), "they can choose: {page}");
    }
}

/// Not all providers have it, and players can refuse it.
#[tokio::test]
async fn without_private_storage_nothing_private_is_uploaded() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    fake.lock().has_private_storage = false;
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now() - 9).await;
    assert_eq!(fake.levels(), [Some(1), None]);
    let page = get(&service, "/account", &bob).await.body;
    assert!(
        page.contains(r#"<option value="private" disabled>"#),
        "{page}"
    );

    // Someone could send it anyway, and it was allowed when they opened the page.
    post(&service, "/account", &bob, "here%2F7=private").await;
    submit(&service, &key, 2, now()).await;
    assert_eq!(fake.levels(), [None, None]);
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
}

/// Someone can refuse it later, or move to a provider without it.
#[tokio::test]
async fn private_records_that_are_out_of_reach_do_not_block_the_rest() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    post(&service, "/account", &bob, "new=private").await;
    let first = now() - 50;
    submit(&service, &key, 1, first).await;
    assert_eq!(fake.levels(), [None, Some(1)]);

    fake.lock().has_private_storage = false;
    let bob = visit(&service, true).await;
    submit(&service, &key, 2, first + 1).await;
    assert_eq!(fake.levels(), [None, Some(1)], "never public instead");
    let saved = post(&service, "/account", &bob, "here%2F7=public").await;
    assert_eq!(saved.headers["location"], "/account");
    submit(&service, &key, 3, first + 2).await;
    assert_eq!(fake.levels(), [Some(3), Some(1)]);
    let left = "private records are still at your provider";
    let page = get(&service, "/account", &bob).await.body;
    assert!(page.contains(left), "{page}");

    let ended = fake.lock().ended.len();
    let deleted = post(&service, "/account/delete", &bob, "").await;
    assert_eq!(deleted.headers["location"], "/account");
    assert_eq!(fake.levels(), [None, Some(1)]);
    assert_eq!(fake.lock().ended.len(), ended + 1);
    let page = get(&service, "/account", &bob).await.body;
    assert!(page.contains(left), "{page}");

    fake.lock().has_private_storage = true;
    let bob = visit(&service, true).await;
    let deleted = post(&service, "/account/delete", &bob, "").await;
    assert_eq!(deleted.headers["location"], "/account");
    assert_eq!(fake.levels(), [None, None]);
}

#[tokio::test]
async fn what_the_provider_missed_is_done_later() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    let first = now() - 50;
    submit(&service, &key, 1, first).await;
    let choose = async |place: &str| {
        let saved = post(&service, "/account", &bob, &format!("here%2F7={place}")).await;
        saved.headers["location"].clone()
    };

    fake.lock().is_down = true;
    assert_eq!(choose("private").await, "/account?unsaved=true");
    let page = get(&service, "/account?unsaved=true", &bob).await.body;
    assert!(page.contains("class=\"error\""), "{page}");
    assert_eq!(fake.levels(), [Some(1), None]);
    let public = get(&service, PAGE, "").await;
    assert_eq!(public.status, StatusCode::NOT_FOUND, "hidden here at least");
    let failed = submit(&service, &key, 2, first + 1).await;
    assert_eq!(failed, StatusCode::BAD_GATEWAY);

    // They can try again, or wait for the next sheet.
    fake.lock().is_down = false;
    assert_eq!(choose("private").await, "/account");
    assert_eq!(fake.levels(), [None, Some(1)]);
    fake.lock().is_down = true;
    assert_eq!(choose("public").await, "/account?unsaved=true");
    fake.lock().is_down = false;
    submit(&service, &key, 2, first + 1).await;
    assert_eq!(fake.levels(), [Some(2), None]);
}

#[tokio::test]
async fn players_can_delete_it_all() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    let first = now() - 50;
    submit(&service, &key, 1, first).await;

    fake.lock().is_down = true;
    let failed = post(&service, "/account/delete", &bob, "").await;
    assert_eq!(failed.headers["location"], "/account?undeleted=true");
    let page = get(&service, "/account?undeleted=true", &bob).await.body;
    assert!(page.contains("Delete everything again"), "{page}");
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
    assert!(fake.lock().ended.is_empty(), "it's still needed");

    fake.lock().is_down = false;
    // They wanted to stop, so nothing new comes before that worked.
    let mut other = sheet(1);
    other.character_id = 8;
    submit_sheet(&service, &key, other, now()).await;
    let new = (Place::Public, format!("{HERE}:8"));
    assert!(!fake.lock().records.contains_key(&new));
    let done = post(&service, "/account/delete", &bob, "").await;
    assert_eq!(done.headers["location"], "/account");
    assert_eq!(fake.levels(), [None, None]);
    assert_eq!(fake.lock().ended.len(), 1);
    submit(&service, &key, 2, now()).await;
    assert_eq!(fake.levels(), [None, None]);
    let page = get(&service, "/account", &bob).await.body;
    assert!(!page.contains("Bob &lt;b&gt;"), "{page}");

    // Allowing it again isn't enough to publish anything.
    let bob = visit(&service, true).await;
    let page = get(&service, "/account", &bob).await.body;
    assert!(
        page.contains(r#"<option value="nowhere" selected>"#),
        "{page}"
    );
    for id in [7, 9] {
        let mut newer = sheet(3);
        newer.character_id = id;
        submit_sheet(&service, &key, newer, now() + 1).await;
    }
    assert!(fake.lock().records.is_empty());
}

/// Whoever signs in without the tick keeps their records, but may want them gone later.
#[tokio::test]
async fn choices_count_again_after_a_break() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now() - 50).await;
    fake.lock().is_down = true;
    post(&service, "/account", &bob, "here%2F7=nowhere").await;
    fake.lock().is_down = false;
    let bob = visit(&service, false).await;
    let page = get(&service, "/account", &bob).await.body;
    assert!(!page.contains("Bob &lt;b&gt;"), "{page}");
    assert_eq!(fake.levels(), [Some(1), None]);

    visit(&service, true).await;
    submit(&service, &key, 2, now()).await;
    assert_eq!(fake.levels(), [None, None]);
}

#[tokio::test]
async fn only_players_themselves_get_into_their_account() {
    let key = Key::generate().unwrap();
    let service = service_with(&key, Fake::default());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now()).await;
    let launcher = sign_in(&service, "bob.example.org").await["session"].clone();
    let launcher = format!("__Host-visit={}", launcher.as_str().unwrap());
    visit(&service, true).await;
    submit(&service, &key, 1, now() + 1).await;
    for cookie in ["", "__Host-visit=guess", &launcher] {
        for page in ["/account", SHEET] {
            let page = get(&service, page, cookie).await;
            assert_eq!(page.status, StatusCode::SEE_OTHER);
            assert_eq!(page.headers["location"], "/sign-in");
        }
    }
    // Sites on other names of the same domain, such as players' handles, send the cookie too.
    let forms = ["/account", "/account/delete", "/account/sign-out"];
    for from in [None, Some("same-site"), Some("cross-site"), Some("none")] {
        for path in forms {
            let answer = post_from(&service, path, &bob, "here%2F7=nowhere", from).await;
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path} {from:?}");
        }
    }
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);
    let session = bob.strip_prefix("__Host-visit=").unwrap();
    let wanted = json!({"server": "here", "account": "a"});
    let ticket = ask_ticket(&service, session, wanted).await;
    assert_eq!(ticket.status, StatusCode::UNAUTHORIZED, "it's no launcher");

    let wrong = post(&service, "/account", &bob, "here%2F7=everywhere").await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    let out = post(&service, "/account/sign-out", &bob, "").await;
    assert_eq!(out.headers["location"], "/");
    let page = get(&service, "/account", &bob).await;
    assert_eq!(page.headers["location"], "/sign-in");
}

#[tokio::test]
async fn the_site_says_if_someone_was_not_signed_in() {
    let service = service();
    let page = get(&service, "/sign-in", "").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(!page.body.contains("launcher") && !page.body.contains("elsewhere"));
    begin_with(&service, "handle=bob.example.org".into()).await;
    let refused = "/callback?state=state&error=access_denied";
    let back = get(&service, refused, "__Host-login=state").await;
    assert_eq!(back.status, StatusCode::BAD_REQUEST);
    assert!(back.body.contains("/sign-in"), "{}", back.body);
    for half in ["port=5555", "challenge=a"] {
        let page = get(&service, &format!("/sign-in?{half}"), "").await;
        assert_eq!(page.status, StatusCode::BAD_REQUEST, "{half}");
    }
}

async fn report(service: &Router, key: &Key, since: u64, snapshot: u64) -> StatusCode {
    let report = Report {
        since,
        accounts: Some(3),
        snapshot,
    };
    let body = report.sign(HERE, key).unwrap().to_string();
    let request = Request::post("/reports").header(header::CONTENT_TYPE, "application/json");
    send(service, request.body(Body::from(body)).unwrap())
        .await
        .status
}

/// Wait for what the service does after its answer.
async fn eventually(mut is_so: impl FnMut() -> bool) {
    for _ in 0..200 {
        if is_so() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("it never was");
}

/// The test server forgets its characters whenever it restarts.
#[tokio::test]
async fn characters_of_an_old_world_are_gone() {
    let key = Key::generate().unwrap();
    let fake = Fake::default();
    let service = service_with(&key, fake.clone());
    let bob = visit(&service, true).await;
    let start = now() - 100;
    assert_eq!(
        report(&service, &key, start, start).await,
        StatusCode::NO_CONTENT
    );
    submit(&service, &key, 1, start + 1).await;
    // The same world again.
    report(&service, &key, start, start + 2).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);
    post(&service, "/account", &bob, "here%2F7=private").await;
    assert_eq!(fake.levels(), [None, Some(1)]);

    // The provider is down when it starts over, so that's done after the next report.
    fake.lock().is_down = true;
    report(&service, &key, start + 10, start + 10).await;
    let page = get(&service, "/account", &bob).await.body;
    assert!(!page.contains("Bob &lt;b&gt;"), "{page}");
    assert_eq!(
        get(&service, SHEET, &bob).await.status,
        StatusCode::NOT_FOUND
    );
    // Whoever still has it can't bring it back.
    submit(&service, &key, 1, start + 9).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    fake.lock().is_down = false;
    assert_eq!(fake.levels(), [None, Some(1)]);
    report(&service, &key, start + 10, start + 11).await;
    eventually(|| fake.levels() == [None, None]).await;

    // A new one can have the same number. The choice was for the old one.
    submit(&service, &key, 5, start + 12).await;
    assert_eq!(fake.levels(), [Some(5), None]);
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);

    // This one comes before the old record is deleted.
    fake.lock().is_down = true;
    report(&service, &key, start + 20, start + 20).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
    fake.lock().is_down = false;
    submit(&service, &key, 6, start + 21).await;
    report(&service, &key, start + 20, start + 22).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(fake.levels(), [Some(6), None]);

    // The old record goes even if the new one never arrives.
    fake.lock().is_down = true;
    report(&service, &key, start + 30, start + 30).await;
    let failed = submit(&service, &key, 7, start + 31).await;
    assert_eq!(failed, StatusCode::BAD_GATEWAY);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    fake.lock().is_down = false;
    assert_eq!(fake.levels(), [Some(6), None]);
    report(&service, &key, start + 30, start + 32).await;
    eventually(|| fake.levels() == [None, None]).await;
    submit(&service, &key, 7, start + 33).await;
    assert_eq!(fake.levels(), [Some(7), None]);
}

#[tokio::test]
async fn only_reports_that_the_server_signed_now_are_taken() {
    let key = Key::generate().unwrap();
    let service = service_with(&key, Fake::default());
    allow(&service).await;
    let first = now() - 50;
    submit(&service, &key, 1, first).await;
    let other = Key::generate().unwrap();
    let wrong = report(&service, &other, first + 1, now()).await;
    assert_eq!(wrong, StatusCode::FORBIDDEN);
    let ahead = report(&service, &key, first + 1, now() + 3600).await;
    assert_eq!(ahead, StatusCode::BAD_REQUEST);
    report(&service, &key, first, first + 5).await;
    // Someone sends an older one again, or the server's clock went back.
    let old = report(&service, &key, first + 1, first + 4).await;
    assert_eq!(old, StatusCode::NO_CONTENT);
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);
}

#[tokio::test]
async fn everyone_can_see_the_servers_and_their_public_characters() {
    let key = Key::generate().unwrap();
    let service = service_with(&key, Fake::default());
    let home = get(&service, "/", "").await.body;
    assert!(
        home.contains(r#"<a href="/servers/here">&lt;Here&gt;</a>"#),
        "{home}"
    );
    let page = get(&service, "/servers/here", "").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("None yet"), "{}", page.body);
    let missing = get(&service, "/servers/there", "").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let bob = visit(&service, true).await;
    let start = now() - 50;
    report(&service, &key, start, start).await;
    for (id, name, level) in [
        (7, "Bob <b>", 9),
        (8, "Bob's Mule / 2", 21),
        (9, "Hidden", 5),
    ] {
        let mut sheet = sheet(level);
        (sheet.character_id, sheet.name) = (id, name.into());
        submit_sheet(&service, &key, sheet, start + 1).await;
    }
    post(&service, "/account", &bob, "here%2F9=private").await;

    let home = get(&service, "/", "").await.body;
    assert!(home.contains("3 accounts, 2 public characters"), "{home}");
    let page = get(&service, "/servers/here", "").await.body;
    assert!(page.contains("play.example.org") && page.contains("3 accounts"));
    assert!(!page.contains("Hidden"), "{page}");
    let links: Vec<_> = page.split("href=\"").skip(1).collect();
    let links = links.iter().map(|it| it.split('"').next().unwrap());
    let links: Vec<_> = links.filter(|it| it.contains("/characters/")).collect();
    assert_eq!(links.len(), 2, "{page}");
    for (link, level) in links.iter().zip([21, 9]) {
        // As browsers do.
        let link = link.replace("&#39;", "'");
        let sheet = get(&service, &link, "").await;
        assert_eq!(sheet.status, StatusCode::OK, "{link}");
        assert!(sheet.body.contains(&format!("Level {level} ")), "{link}");
    }

    // After it starts over, or without the number.
    let report = Report {
        since: start + 5,
        accounts: None,
        snapshot: start + 5,
    };
    let body = report.sign(HERE, &key).unwrap().to_string();
    let request = Request::post("/reports").header(header::CONTENT_TYPE, "application/json");
    send(&service, request.body(Body::from(body)).unwrap()).await;
    let home = get(&service, "/", "").await.body;
    assert!(
        home.contains("0 public characters") && !home.contains("accounts,"),
        "{home}"
    );
}

/// Answers as the server with `key`, and counts how often it was asked. Returns its port.
async fn answering(key: &Key) -> (u16, Arc<Mutex<u32>>) {
    let key = Key::from_secret(&key.secret()).unwrap();
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    tokio::spawn(async move {
        let mut buffer = [0; 256];
        loop {
            let (length, from) = socket.recv_from(&mut buffer).await.unwrap();
            *count.lock().unwrap() += 1;
            let answer = key.answer(&buffer[..length]).unwrap();
            socket.send_to(&answer, from).await.unwrap();
        }
    });
    (port, asked)
}

fn registration(name: &str, port: u16) -> Registration {
    Registration {
        site: "https://site.example.org".into(),
        name: name.into(),
        host: "127.0.0.1".into(),
        port,
        snapshot: now() - 60,
    }
}

async fn register(service: &Router, key: &Key, it: Registration) -> (StatusCode, Value) {
    let body = it.sign(key).unwrap().to_string();
    let request = Request::post("/servers").header(header::CONTENT_TYPE, "application/json");
    let answer = send(service, request.body(Body::from(body)).unwrap()).await;
    let body = serde_json::from_str(&answer.body).unwrap_or_default();
    (answer.status, body)
}

/// Send a sheet of bob's from the server with this DID.
async fn submit_as(service: &Router, key: &Key, server: &str, snapshot: u64) -> StatusCode {
    let submission = Submission::sign(sheet(5), DID, server, snapshot, key).unwrap();
    let request = Request::post("/characters").header(header::CONTENT_TYPE, "application/json");
    let body = serde_json::to_string(&submission).unwrap();
    send(service, request.body(Body::from(body)).unwrap())
        .await
        .status
}

#[tokio::test]
async fn anyone_can_register_their_server() {
    let service = service();
    let key = Key::generate().unwrap();
    let (port, asked) = answering(&key).await;
    let (status, answer) = register(&service, &key, registration("Bob's <b>", port)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let did = answer["did"].as_str().unwrap();
    let id = did
        .strip_prefix("did:web:site.example.org:servers:")
        .unwrap();
    assert_eq!(id.len(), 16);
    assert_eq!(*asked.lock().unwrap(), 1);

    let document = get(&service, &format!("/servers/{id}/did.json"), "").await;
    let document: Value = serde_json::from_str(&document.body).unwrap();
    assert_eq!(document["id"], did);
    let public = key.public().unwrap().to_string();
    assert_eq!(
        document["verificationMethod"][0]["publicKeyMultibase"],
        public
    );
    let home = get(&service, "/", "").await.body;
    assert!(home.contains("Bob&#39;s &lt;b&gt;"), "{home}");
    let page = get(&service, &format!("/servers/{id}"), "").await.body;
    assert!(page.contains(did), "{page}");

    // It could make up characters of anyone, so only its players count. It doesn't hear that.
    allow(&service).await;
    let answer = submit_as(&service, &key, did, now() - 10).await;
    assert_eq!(answer, StatusCode::NO_CONTENT);
    let page = get(&service, &format!("/servers/{id}"), "").await.body;
    assert!(page.contains("0 public characters"), "{page}");

    // However a player calls it, the ticket is for its DID.
    let session = sign_in(&service, "bob.example.org").await["session"].clone();
    let address = format!("127.0.0.1:{port}");
    for name in [did, id, &address, "127.0.0.1"] {
        let wanted = json!({"server": name, "account": "a"});
        let answer = ask_ticket(&service, session.as_str().unwrap(), wanted).await;
        assert_eq!(answer.status, StatusCode::OK, "{name}: {}", answer.body);
        let answer: Value = serde_json::from_str(&answer.body).unwrap();
        assert_eq!(answer["server"]["did"], did);
        assert_eq!(answer["server"]["port"], port);
        let ticket = Base64UrlUnpadded::decode_vec(answer["ticket"].as_str().unwrap()).unwrap();
        assert!(ticket.windows(did.len()).any(|it| it == did.as_bytes()));
    }

    // It sends sheets with the same key. The launcher's sign-in was without the tick.
    allow(&service).await;
    let answer = submit_as(&service, &key, did, now() - 5).await;
    assert_eq!(answer, StatusCode::NO_CONTENT);
    let page = get(&service, &format!("/servers/{id}"), "").await.body;
    assert!(page.contains("1 public character<"), "{page}");

    // A new name doesn't change who it is, or need another challenge.
    let renamed = Registration {
        snapshot: now() - 50,
        ..registration("Dereth", port)
    };
    let (status, answer) = register(&service, &key, renamed).await;
    assert_eq!(
        (status, answer["did"].as_str()),
        (StatusCode::OK, Some(did))
    );
    assert_eq!(*asked.lock().unwrap(), 1);
    // Someone could send the old one again.
    let (status, _) = register(&service, &key, registration("Bob's <b>", port)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let list = get(&service, "/servers", "").await.body;
    assert!(list.contains("Dereth") && !list.contains("Bob"), "{list}");
}

#[tokio::test]
async fn no_server_can_pass_for_another() {
    let service = service();
    let (key, evil) = (Key::generate().unwrap(), Key::generate().unwrap());
    let (port, _) = answering(&key).await;
    let (evil_port, _) = answering(&evil).await;
    register(&service, &key, registration("Dereth", port)).await;
    let (status, _) = register(&service, &evil, registration("Evil", evil_port)).await;
    assert_eq!(status, StatusCode::OK);
    let later = |name: &str, port| Registration {
        snapshot: now() - 40,
        ..registration(name, port)
    };
    for (name, port) in [
        // The others' names and addresses, also those of the ones that come with the site.
        ("dereth", evil_port),
        (" DERETH ", evil_port),
        ("<here>", evil_port),
        ("Evil", port),
        ("Dereth", port),
        ("Nobody is there", 1),
    ] {
        let (status, answer) = register(&service, &evil, later(name, port)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{name} {port}: {answer}");
    }
    let built_in = Registration {
        host: "play.example.org".into(),
        ..later("Evil", 9000)
    };
    assert_eq!(
        register(&service, &evil, built_in).await.0,
        StatusCode::CONFLICT
    );
    let elsewhere = Registration {
        site: "https://other.example.org".into(),
        ..later("Evil", evil_port)
    };
    assert_eq!(
        register(&service, &evil, elsewhere).await.0,
        StatusCode::FORBIDDEN
    );
    let old = Registration {
        snapshot: now() - 3600,
        ..later("Evil", evil_port)
    };
    assert_eq!(
        register(&service, &evil, old).await.0,
        StatusCode::BAD_REQUEST
    );
    let list: Value = serde_json::from_str(&get(&service, "/servers", "").await.body).unwrap();
    let names: Vec<_> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|it| &it["name"])
        .collect();
    assert_eq!(names, ["<Here>", "Dereth", "Evil"]);
}

#[tokio::test]
async fn the_start_page_says_who_is_signed_in() {
    let key = Key::generate().unwrap();
    let service = service_with(&key, Fake::default());
    for nobody in ["", "__Host-visit=guess"] {
        let page = get(&service, "/", nobody).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains("href=\"/sign-in\""), "{}", page.body);
        assert!(!page.body.contains("Sign out"), "{}", page.body);
    }

    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now()).await;
    let page = get(&service, "/", &bob).await.body;
    for part in ["bob.example.org", DID, "1 character<", "href=\"/account\""] {
        assert!(page.contains(part), "{part}: {page}");
    }
    assert!(!page.contains("href=\"/sign-in\""), "{page}");
    let form = "<form method=\"post\" action=\"/account/sign-out\">";
    assert!(page.contains(form), "{page}");

    post(&service, "/account/sign-out", &bob, "").await;
    let page = get(&service, "/", &bob).await.body;
    assert!(!page.contains("bob.example.org"), "{page}");

    // Both account pages lead back, also the one without characters.
    for publish in [true, false] {
        let bob = visit(&service, publish).await;
        let page = get(&service, "/account", &bob).await.body;
        assert!(page.contains("<a href=\"/\">"), "{publish}: {page}");
    }
}

#[tokio::test]
async fn moderators_can_hide_a_character() {
    let key = Key::generate().unwrap();
    let provider = Fake::default();
    let service = moderated_by(&[DID], &key, provider.clone());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now()).await;
    let page = get(&service, "/", &bob).await.body;
    assert!(page.contains("href=\"/moderation\""), "{page}");
    // Only they see the button.
    assert!(!get(&service, PAGE, "").await.body.contains("Hide"));
    let page = get(&service, PAGE, &bob).await.body;
    assert!(page.contains("action=\"/moderation\""), "{page}");

    let one = format!("server=here&did={DID}&id=7");
    let hidden = post(&service, "/moderation", &bob, &format!("{one}&hide=true")).await;
    assert_eq!(hidden.status, StatusCode::SEE_OTHER, "{}", hidden.body);
    // Also after the next sheet, and when the player chooses again.
    submit(&service, &key, 2, now() + 1).await;
    for place in ["private", "public"] {
        post(&service, "/account", &bob, &format!("here%2F7={place}")).await;
    }
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::NOT_FOUND);
    let page = get(&service, "/servers/here", "").await.body;
    assert!(page.contains("0 public characters"), "{page}");
    assert!(!page.contains("Bob"), "{page}");
    // The record is the player's own, and they can see what happened.
    assert_eq!(provider.levels(), [Some(2), None]);
    let page = get(&service, "/account", &bob).await.body;
    assert!(page.contains("hidden by a moderator"), "{page}");

    let page = get(&service, "/moderation", &bob).await.body;
    assert!(
        page.contains("Bob") && page.contains("Show again"),
        "{page}"
    );
    post(&service, "/moderation", &bob, &format!("{one}&hide=false")).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);
    let page = get(&service, "/moderation", &bob).await.body;
    assert!(!page.contains("Bob"), "{page}");
}

/// Its name would still be in the list of moderators.
#[tokio::test]
async fn moderators_do_not_see_what_is_private_now() {
    let key = Key::generate().unwrap();
    let service = moderated_by(&[DID], &key, Fake::default());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now()).await;
    let hide = format!("server=here&did={DID}&id=7&hide=true");
    post(&service, "/moderation", &bob, &hide).await;
    post(&service, "/account", &bob, "here%2F7=private").await;
    let page = get(&service, "/moderation", &bob).await.body;
    assert!(
        page.contains("Show again") && !page.contains("Bob"),
        "{page}"
    );
}

/// Then another character can have the ID.
#[tokio::test]
async fn hiding_ends_with_the_world() {
    let key = Key::generate().unwrap();
    let service = moderated_by(&[DID], &key, Fake::default());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now() - 20).await;
    let hide = format!("server=here&did={DID}&id=7&hide=true");
    post(&service, "/moderation", &bob, &hide).await;
    report(&service, &key, now() + 2, now() + 3).await;
    submit(&service, &key, 1, now() + 4).await;
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);
    let page = get(&service, "/moderation", &bob).await.body;
    assert!(!page.contains("Show again"), "{page}");
}

#[tokio::test]
async fn moderators_can_hide_a_server() {
    let key = Key::generate().unwrap();
    let service = moderated_by(&[DID], &key, Fake::default());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now()).await;
    let page = get(&service, "/servers/here", &bob).await.body;
    assert!(page.contains("Hide this server"), "{page}");

    let hidden = post(&service, "/moderation", &bob, "server=here&hide=true").await;
    assert_eq!(hidden.status, StatusCode::SEE_OTHER, "{}", hidden.body);
    assert!(!get(&service, "/", "").await.body.contains("Here"));
    assert_eq!(get(&service, "/servers", "").await.body, "[]");
    for path in ["/servers/here", PAGE] {
        let page = get(&service, path, "").await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
    }
    // It's still the same server, for whoever plays there.
    let document = get(&service, "/servers/here/did.json", "").await;
    assert_eq!(document.status, StatusCode::OK);
    let session = sign_in(&service, "bob.example.org").await["session"].clone();
    let wanted = json!({"server": "here", "account": "a", "create": true});
    let ticket = ask_ticket(&service, session.as_str().unwrap(), wanted).await;
    assert_eq!(ticket.status, StatusCode::OK, "{}", ticket.body);

    let page = get(&service, "/moderation", &bob).await.body;
    assert!(page.contains("&lt;Here&gt;"), "{page}");
    post(&service, "/moderation", &bob, "server=here&hide=false").await;
    let page = get(&service, "/servers/here", "").await;
    assert_eq!(page.status, StatusCode::OK);
}

#[tokio::test]
async fn only_moderators_can_hide_things() {
    let key = Key::generate().unwrap();
    let service = moderated_by(&["did:web:alice.example.org"], &key, Fake::default());
    let bob = visit(&service, true).await;
    submit(&service, &key, 1, now()).await;
    for path in ["/", "/servers/here", PAGE] {
        let page = get(&service, path, &bob).await.body;
        assert!(!page.contains("/moderation"), "{path}: {page}");
    }
    let hide = "server=here&hide=true";
    for cookie in ["", &bob] {
        let page = get(&service, "/moderation", cookie).await;
        assert_ne!(page.status, StatusCode::OK);
        assert!(!page.body.contains("Hidden"), "{}", page.body);
        post(&service, "/moderation", cookie, hide).await;
    }
    assert_eq!(get(&service, PAGE, "").await.status, StatusCode::OK);

    // Nor other sites, through the browser of one.
    let service = moderated_by(&[DID], &key, Fake::default());
    let bob = visit(&service, true).await;
    let sent = post_from(&service, "/moderation", &bob, hide, Some("same-site")).await;
    assert_eq!(sent.status, StatusCode::FORBIDDEN);
    assert_eq!(
        get(&service, "/servers/here", "").await.status,
        StatusCode::OK
    );
}

/// Or if the address belongs to someone else now.
#[tokio::test]
async fn an_operator_who_lost_the_key_starts_over() {
    let service = service();
    let lost = Key::generate().unwrap();
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    drop(socket);
    let answer_as = |key: &Key| {
        let key = Key::from_secret(&key.secret()).unwrap();
        tokio::spawn(async move {
            let socket = tokio::net::UdpSocket::bind(("127.0.0.1", port))
                .await
                .unwrap();
            let mut buffer = [0; 256];
            let (length, from) = socket.recv_from(&mut buffer).await.unwrap();
            let answer = key.answer(&buffer[..length]).unwrap();
            socket.send_to(&answer, from).await.unwrap();
        })
    };
    let server = answer_as(&lost);
    let (_, first) = register(&service, &lost, registration("Dereth", port)).await;
    server.await.unwrap();
    // Bob has a character there.
    let session = sign_in(&service, "bob.example.org").await["session"].clone();
    let did = first["did"].as_str().unwrap();
    let wanted = json!({"server": did, "account": "a"});
    ask_ticket(&service, session.as_str().unwrap(), wanted).await;
    let cookie = visit(&service, true).await;
    submit_as(&service, &lost, did, now()).await;

    let new = Key::generate().unwrap();
    let server = answer_as(&new);
    let (status, second) = register(&service, &new, registration("Dereth", port)).await;
    server.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_ne!(first["did"], second["did"]);
    let list: Value = serde_json::from_str(&get(&service, "/servers", "").await.body).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    // The character is still from the old one.
    let page = get(&service, "/account", &cookie).await.body;
    let id = did.rsplit(':').next().unwrap();
    assert!(page.contains("Dereth") && page.contains(id), "{page}");
    assert!(!page.contains(&format!(">{id}")), "{page}");
}
