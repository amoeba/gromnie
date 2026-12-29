//! Finds out who someone is, by having them sign in at their own provider, and writes the
//! character records of those who allowed it.

use std::{future::Future, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail, ensure};
use atproto_client::{
    client::{Auth, DPoPAuth},
    com::atproto::repo::{
        DeleteRecordRequest, DeleteRecordResponse, PutRecordRequest, PutRecordResponse,
        delete_record, put_record,
    },
};
use atproto_identity::{
    egress::public_resolver,
    key::{KeyData, KeyType, generate_key, identify_key, to_public},
    resolve::{HickoryDnsResolver, InnerIdentityResolver},
};
use atproto_oauth::{
    errors::OAuthClientError,
    jwk, pkce, reqwest,
    resources::{AuthorizationServer, pds_resources},
    workflow::{
        OAuthClient, OAuthRequest, OAuthRequestState, TokenTypeHint, generate_state,
        oauth_complete, oauth_init, oauth_refresh, oauth_revoke,
    },
};
use atproto_space::SpaceUri;
use atproto_space_client::{
    CreateSpace, Policy, PutRecord, SpaceSession, access::SpaceLimits, create_space, records,
};
use chrono::Utc;
use gromnie_server_sheets::COLLECTION;
use serde_json::{Value, json};
use url::Url;

use crate::characters::Place;

/// Only who they are. This can't read or write anything of theirs.
const SCOPE: &str = "atproto";
/// Also to write their character records, and nothing else: `PUBLISH` and `PRIVATE`, but with a
/// text of ours that says what it's for. Providers look that up, see the README.
const CHARACTERS: &str = "include:net.treestats.ac.authCharacters";
/// To write public ones.
const PUBLISH: &str = "repo:net.treestats.ac.character";
/// The same in a space of theirs, which this can create. Providers that don't have spaces
/// leave this out of what they grant.
const PRIVATE: &str =
    "space:net.treestats.ac.private?collection=net.treestats.ac.character&manage=create";
/// The type of that space, and which one of that type it is.
const SPACE: (&str, &str) = ("net.treestats.ac.private", "self");
/// All that a provider answers about a record in a space.
const SPACE_LIMITS: SpaceLimits = SpaceLimits {
    timeout: Duration::from_secs(10),
    max_response_bytes: 64 * 1024,
};

/// How long a provider can take to answer all that beginning a login asks.
const PATIENCE: Duration = Duration::from_secs(20);

/// How long each text of a provider can be that's kept.
const MAX_TEXT: usize = 2048;

/// Leave out what `finish` doesn't need. Anyone can be a provider, and theirs could be huge.
fn slim(authority: AuthorizationServer) -> Result<AuthorizationServer> {
    let AuthorizationServer {
        issuer,
        token_endpoint,
        revocation_endpoint,
        ..
    } = authority;
    let texts = [
        Some(&issuer),
        Some(&token_endpoint),
        revocation_endpoint.as_ref(),
    ];
    let fits = texts.into_iter().flatten().all(|it| it.len() <= MAX_TEXT);
    ensure!(fits, "the provider's addresses are too long");
    // The texts can have much more room than they need.
    let shrink = |text: String| String::from(text.into_boxed_str());
    Ok(AuthorizationServer {
        issuer: shrink(issuer),
        token_endpoint: shrink(token_endpoint),
        revocation_endpoint: revocation_endpoint.map(shrink),
        ..Default::default()
    })
}

/// What kind of error this is, for the log. The rest of it can be from the player's provider,
/// or say who they are.
pub fn kind(err: &anyhow::Error) -> String {
    let Some(err) = err.downcast_ref::<OAuthClientError>() else {
        return "Other".into();
    };
    if let OAuthClientError::ServerRefused { status, .. } = err {
        return format!("ServerRefused {status}");
    }
    // It starts with the name in the code.
    let name = format!("{err:?}");
    let end = name.find(|c: char| !c.is_ascii_alphanumeric());
    name[..end.unwrap_or(name.len())].into()
}

pub struct Started<F> {
    /// Comes back with the browser.
    pub state: String,
    /// Where the player signs in.
    pub page: String,
    pub flow: F,
}

pub trait SignIn: Send + Sync + 'static {
    /// What `finish` needs from `begin`.
    type Flow: Send + 'static;

    /// With `publish`, also ask if this can write their character records.
    fn begin(
        &self,
        handle: &str,
        publish: bool,
    ) -> impl Future<Output = Result<Started<Self::Flow>>> + Send;

    /// Returns whoever signed in.
    fn finish(
        &self,
        flow: Self::Flow,
        code: &str,
        issuer: Option<&str>,
    ) -> impl Future<Output = Result<Signed>> + Send;

    /// Use a grant. It only works once, so keep the new one that this returns.
    fn renew(
        &self,
        did: &str,
        grant: &Grant,
    ) -> impl Future<Output = Result<(Grant, Access), NotRenewed>> + Send;

    /// Tell the provider that a grant won't be used anymore, if it can be reached.
    fn end(&self, did: &str, grant: &Grant) -> impl Future<Output = ()> + Send;

    /// Write a character record of whom `access` is from, over the one with that key.
    /// Nothing can be written to nowhere.
    fn write(
        &self,
        access: &Access,
        place: Place,
        rkey: &str,
        record: &Value,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Delete a character record, if it's there.
    fn delete(
        &self,
        access: &Access,
        place: Place,
        rkey: &str,
    ) -> impl Future<Output = Result<()>> + Send;
}

/// Lets this service write someone's character records, until they or their provider end it.
/// Whoever has it and the service's key can do that, so never print it.
#[derive(Clone, PartialEq)]
pub struct Grant {
    pub refresh_token: String,
    pub dpop_key: String,
    /// Whether it's also for private ones.
    pub private: bool,
}

/// The same for a few minutes.
pub struct Access {
    pub did: String,
    pub pds: String,
    pub token: String,
    pub dpop_key: String,
}

pub struct Signed {
    pub did: String,
    /// If they were asked for it and agreed.
    pub grant: Option<Grant>,
}

pub enum NotRenewed {
    /// The provider says that the grant is over.
    Over,
    Failed(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for NotRenewed {
    fn from(err: E) -> Self {
        Self::Failed(err.into())
    }
}

pub struct Atproto {
    client: OAuthClient,
    http: reqwest::Client,
    identities: InnerIdentityResolver,
}

pub struct Flow {
    request: OAuthRequest,
    dpop_key: KeyData,
    authority: AuthorizationServer,
}

impl Atproto {
    /// `host` is the public name of this service.
    pub fn new(host: &str, key: KeyData) -> Result<Self> {
        // Players choose which hosts this talks to, so it refuses private addresses and
        // redirects. A proxy would look the addresses up itself.
        let http = reqwest::Client::builder()
            .user_agent("atproto-sign-in")
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(public_resolver()))
            .no_proxy()
            .build()?;
        Ok(Self {
            client: OAuthClient {
                redirect_uri: format!("https://{host}/callback"),
                client_id: format!("https://{host}/client-metadata.json"),
                private_signing_key_data: key,
            },
            identities: InnerIdentityResolver {
                dns_resolver: Arc::new(HickoryDnsResolver::create_resolver(&[])),
                http_client: http.clone(),
                plc_hostname: "plc.directory".to_owned(),
            },
            http,
        })
    }

    /// What providers read about this service.
    pub fn metadata(&self) -> Result<Value> {
        let client = &self.client;
        let home = client.client_id.trim_end_matches("client-metadata.json");
        Ok(json!({
            "client_id": client.client_id,
            "client_name": "Asheron's Call sign-in",
            "client_uri": home,
            "application_type": "web",
            "redirect_uris": [client.redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "scope": format!("{SCOPE} {CHARACTERS} {PUBLISH} {PRIVATE}"),
            "dpop_bound_access_tokens": true,
            "token_endpoint_auth_method": "private_key_jwt",
            "token_endpoint_auth_signing_alg": "ES256",
            "jwks": {"keys": [jwk::generate(&to_public(&client.private_signing_key_data)?)?]},
        }))
    }

    async fn start(&self, handle: &str, publish: bool) -> Result<Started<Flow>> {
        let player = self.identities.resolve_verified(handle).await?;
        ensure!(player.id.len() <= 255, "the DID is too long for a ticket");
        let pds = (*player.pds_endpoints_validated().first().context("no PDS")?).to_owned();
        let (_, authority) = pds_resources(&self.http, &pds).await?;
        let dpop_key = generate_key(KeyType::P256Private)?;
        let (pkce_verifier, code_challenge) = pkce::generate();
        let mut state = OAuthRequestState {
            state: generate_state(),
            code_challenge,
            scope: SCOPE.to_owned(),
        };
        let request_uri = self
            .ask(&authority, &dpop_key, handle, &mut state, publish)
            .await?;
        let mut page = Url::parse(&authority.authorization_endpoint)?;
        page.query_pairs_mut()
            .append_pair("client_id", &self.client.client_id)
            .append_pair("request_uri", &request_uri);
        let now = Utc::now();
        let request = OAuthRequest {
            oauth_state: state.state.clone(),
            subject: player.id,
            issuer: authority.issuer.clone(),
            pkce_verifier,
            signing_public_key: to_public(&self.client.private_signing_key_data)?.to_string(),
            dpop_private_key: dpop_key.to_string(),
            created_at: now,
            expires_at: now + crate::logins::SIGN_IN_TIME,
        };
        Ok(Started {
            state: state.state,
            page: page.into(),
            flow: Flow {
                request,
                dpop_key,
                authority: slim(authority)?,
            },
        })
    }

    /// Tell the provider what this is about to ask the player. Returns its name for that.
    async fn ask(
        &self,
        authority: &AuthorizationServer,
        dpop_key: &KeyData,
        handle: &str,
        state: &mut OAuthRequestState,
        publish: bool,
    ) -> Result<String> {
        let (http, client, hint) = (&self.http, &self.client, Some(handle));
        if publish {
            state.scope = format!("{SCOPE} {CHARACTERS}");
        }
        let mut asked = oauth_init(http, client, dpop_key, hint, authority, state).await;
        // It doesn't know such permissions, or couldn't look ours up.
        if publish && asked.as_ref().is_err_and(is_wrong_scope) {
            state.scope = format!("{SCOPE} {PUBLISH} {PRIVATE}");
            asked = oauth_init(http, client, dpop_key, hint, authority, state).await;
        }
        Ok(asked?.request_uri)
    }
}

fn is_wrong_scope(err: &OAuthClientError) -> bool {
    matches!(err, OAuthClientError::ServerRefused { error, .. } if error.as_deref() == Some("invalid_scope"))
}

impl SignIn for Atproto {
    type Flow = Flow;

    async fn begin(&self, handle: &str, publish: bool) -> Result<Started<Flow>> {
        tokio::time::timeout(PATIENCE, self.start(handle, publish)).await?
    }

    async fn finish(&self, flow: Flow, code: &str, issuer: Option<&str>) -> Result<Signed> {
        let Flow {
            request,
            dpop_key,
            authority,
        } = flow;
        let did = request.subject.clone();
        let (http, client) = (&self.http, &self.client);
        // This fails if someone else signed in.
        let tokens = oauth_complete(
            http, client, &dpop_key, code, &did, issuer, &request, &authority,
        )
        .await?;
        // Players can agree to less than they were asked for.
        let agreed = |to: &str| {
            let mut scopes = tokens.scope.split_whitespace();
            scopes.any(|it| it.split('?').next() == Some(to))
        };
        let (public, private) = (agreed(PUBLISH), agreed(&format!("space:{}", SPACE.0)));
        let mut grant = None;
        match tokens.refresh_token {
            Some(refresh_token) if public && refresh_token.len() <= MAX_TEXT => {
                grant = Some(Grant {
                    refresh_token,
                    dpop_key: dpop_key.to_string(),
                    private,
                });
            }
            // Who they are is all that this wanted, so sign out again.
            Some(token) => {
                let hint = Some(TokenTypeHint::RefreshToken);
                if let Err(err) =
                    oauth_revoke(http, client, &dpop_key, &token, hint, &authority).await
                {
                    eprintln!("couldn't sign out: {}", kind(&err.into()));
                }
            }
            None => {}
        }
        Ok(Signed { did, grant })
    }

    async fn renew(&self, did: &str, grant: &Grant) -> Result<(Grant, Access), NotRenewed> {
        let dpop_key = identify_key(&grant.dpop_key).map_err(|_| anyhow!("a damaged key"))?;
        let player = self.identities.resolve(did).await?;
        let pds = (*player.pds_endpoints_validated().first().context("no PDS")?).to_owned();
        let old = &grant.refresh_token;
        let renewed = match oauth_refresh(&self.http, &self.client, &dpop_key, old, &player).await {
            Ok(renewed) => renewed,
            Err(OAuthClientError::ServerRefused { error, .. })
                if error.as_deref() == Some("invalid_grant") =>
            {
                return Err(NotRenewed::Over);
            }
            Err(err) => return Err(err.into()),
        };
        // Some providers let it work again.
        let refresh_token = renewed.refresh_token.unwrap_or_else(|| old.clone());
        if refresh_token.len() > MAX_TEXT {
            return Err(NotRenewed::Over);
        }
        let dpop_key = grant.dpop_key.clone();
        let access = Access {
            did: did.to_owned(),
            pds,
            token: renewed.access_token,
            dpop_key: dpop_key.clone(),
        };
        let grant = Grant {
            refresh_token,
            dpop_key,
            private: grant.private,
        };
        Ok((grant, access))
    }

    async fn end(&self, did: &str, grant: &Grant) {
        let revoke = async {
            let dpop_key = identify_key(&grant.dpop_key).map_err(|_| anyhow!("a damaged key"))?;
            let player = self.identities.resolve(did).await?;
            let pds = *player.pds_endpoints_validated().first().context("no PDS")?;
            let (_, authority) = pds_resources(&self.http, pds).await?;
            let hint = Some(TokenTypeHint::RefreshToken);
            let (http, client, token) = (&self.http, &self.client, &grant.refresh_token);
            oauth_revoke(http, client, &dpop_key, token, hint, &authority).await?;
            anyhow::Ok(())
        };
        if let Err(err) = revoke.await {
            eprintln!("couldn't end a grant: {}", kind(&err));
        }
    }

    async fn write(&self, access: &Access, place: Place, rkey: &str, record: &Value) -> Result<()> {
        let dpop_key = access.key()?;
        match place {
            Place::Nowhere => bail!("there's no such place"),
            Place::Public => {
                let request = PutRecordRequest {
                    repo: access.did.clone(),
                    collection: COLLECTION.to_owned(),
                    record_key: rkey.to_owned(),
                    // Providers don't know this type.
                    validate: false,
                    record: record.clone(),
                    swap_commit: None,
                    swap_record: None,
                };
                let auth = access.auth(dpop_key);
                match put_record(&self.http, &auth, &access.pds, request).await? {
                    PutRecordResponse::StrongRef { .. } => Ok(()),
                    PutRecordResponse::Error(_) => bail!("the provider refused the record"),
                }
            }
            Place::Private => {
                let session = access.session(&self.http, &dpop_key);
                let request = PutRecord {
                    space: &access.space()?,
                    repo: &access.did,
                    collection: COLLECTION,
                    rkey,
                    validate: Some(false),
                    record,
                };
                match records::put_record(session, &request).await {
                    Err(err) if err.is_space_not_found() => {}
                    written => return Ok(written.map(drop)?),
                }
                let space = CreateSpace {
                    space_type: SPACE.0,
                    skey: Some(SPACE.1),
                    // Only its owner can read it.
                    policy: Policy::Personal,
                };
                create_space(session, &space).await?;
                records::put_record(session, &request).await?;
                Ok(())
            }
        }
    }

    async fn delete(&self, access: &Access, place: Place, rkey: &str) -> Result<()> {
        let dpop_key = access.key()?;
        match place {
            Place::Nowhere => Ok(()),
            Place::Public => {
                let request = DeleteRecordRequest {
                    repo: access.did.clone(),
                    collection: COLLECTION.to_owned(),
                    record_key: rkey.to_owned(),
                    swap_commit: None,
                    swap_record: None,
                };
                let auth = access.auth(dpop_key);
                match delete_record(&self.http, &auth, &access.pds, request).await? {
                    DeleteRecordResponse::Commit { .. } => Ok(()),
                    DeleteRecordResponse::Error(_) => bail!("the provider kept the record"),
                }
            }
            Place::Private => {
                let (session, space) = (access.session(&self.http, &dpop_key), access.space()?);
                match records::delete_record(session, &space, &access.did, COLLECTION, rkey).await {
                    Err(err) if err.is_space_not_found() => Ok(()),
                    deleted => Ok(deleted?),
                }
            }
        }
    }
}

impl Access {
    fn key(&self) -> Result<KeyData> {
        identify_key(&self.dpop_key).map_err(|_| anyhow!("a damaged key"))
    }

    fn auth(&self, dpop_key: KeyData) -> Auth {
        Auth::DPoP(DPoPAuth {
            dpop_private_key_data: dpop_key,
            oauth_access_token: self.token.clone(),
        })
    }

    fn session<'a>(&'a self, http: &'a reqwest::Client, dpop_key: &'a KeyData) -> SpaceSession<'a> {
        SpaceSession::new(http, &self.pds, dpop_key, &self.token).with_limits(SPACE_LIMITS)
    }

    fn space(&self) -> Result<SpaceUri> {
        let (kind, key) = SPACE;
        Ok(SpaceUri::parse(&format!(
            "at:space/{}/{kind}/{key}",
            self.did
        ))?)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axum::{Form, Json, Router, http::StatusCode, routing::post};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn little_of_a_provider_is_kept() {
        let provider = || AuthorizationServer {
            issuer: "https://a.example.org".into(),
            token_endpoint: "https://a.example.org/token".into(),
            revocation_endpoint: Some("https://a.example.org/revoke".into()),
            scopes_supported: vec![String::new(); 100_000],
            ..Default::default()
        };
        let kept = slim(provider()).unwrap();
        assert_eq!(kept.issuer, "https://a.example.org");
        assert_eq!(kept.token_endpoint, "https://a.example.org/token");
        let revocation = kept.revocation_endpoint.as_deref();
        assert_eq!(revocation, Some("https://a.example.org/revoke"));
        assert!(kept.scopes_supported.is_empty());

        let long = "https://a.example.org/".to_owned() + &"a".repeat(MAX_TEXT);
        for change in [0, 1, 2] {
            let mut provider = provider();
            match change {
                0 => provider.issuer = long.clone(),
                1 => provider.token_endpoint = long.clone(),
                _ => provider.revocation_endpoint = Some(long.clone()),
            }
            assert!(slim(provider).is_err(), "{change}");
        }
    }

    /// Ask a provider that refuses scopes with `refused` in them. Returns those that it got.
    async fn asked(refused: &'static str, publish: bool) -> (Result<String>, Vec<String>) {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let answer = move |Form(form): Form<HashMap<String, String>>| async move {
            let is_refused = form["scope"].contains(refused);
            tx.send(form["scope"].clone()).unwrap();
            if is_refused {
                let why = json!({"error": "invalid_scope", "error_description": "no"});
                (StatusCode::BAD_REQUEST, Json(why))
            } else {
                let asked = json!({"request_uri": "urn:a", "expires_in": 60});
                (StatusCode::CREATED, Json(asked))
            }
        };
        let provider = Router::new().route("/par", post(answer));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, provider).await.unwrap() });

        let key = || generate_key(KeyType::P256Private).unwrap();
        let service = Atproto::new("site.example.org", key()).unwrap();
        let authority = AuthorizationServer {
            pushed_authorization_request_endpoint: format!("{url}/par"),
            issuer: url,
            ..Default::default()
        };
        let mut state = OAuthRequestState {
            state: "a".into(),
            code_challenge: "a".into(),
            scope: SCOPE.into(),
        };
        let handle = "bob.example.org";
        let dpop_key = key();
        let asked = service.ask(&authority, &dpop_key, handle, &mut state, publish);
        let asked = asked.await;
        let mut scopes = Vec::new();
        while let Ok(scope) = rx.try_recv() {
            scopes.push(scope);
        }
        (asked, scopes)
    }

    #[tokio::test]
    async fn providers_that_cannot_look_up_our_text_are_asked_without() {
        let ours = format!("{SCOPE} {CHARACTERS}");
        let (asked_for, scopes) = asked("nothing", true).await;
        assert_eq!(
            (&*asked_for.unwrap(), scopes),
            ("urn:a", vec![ours.clone()])
        );
        let (asked_for, scopes) = asked("include:", true).await;
        let plain = format!("{SCOPE} {PUBLISH} {PRIVATE}");
        assert_eq!((&*asked_for.unwrap(), scopes), ("urn:a", vec![ours, plain]));

        let (asked_for, scopes) = asked("atproto", false).await;
        assert!(asked_for.is_err(), "there's nothing less to ask for");
        assert_eq!(scopes, [SCOPE]);
    }

    #[test]
    fn the_log_does_not_say_who_it_was() {
        let kind = |err: OAuthClientError| kind(&err.into());
        let mismatch = OAuthClientError::TokenSubjectMismatch {
            expected: "did:web:bob.example.org".into(),
            actual: "did:web:ann.example.org".into(),
        };
        assert_eq!(kind(mismatch), "TokenSubjectMismatch");
        let missing = OAuthClientError::TokenResponseMissingSubject;
        assert_eq!(kind(missing), "TokenResponseMissingSubject");
        let refused = OAuthClientError::ServerRefused {
            url: "https://bob.example.org/token".into(),
            status: 400,
            error: Some("bob\nbob".into()),
            description: Some("bob".into()),
            body: "bob".into(),
        };
        assert_eq!(kind(refused), "ServerRefused 400");
        assert_eq!(super::kind(&anyhow::anyhow!("bob")), "Other");
    }
}
