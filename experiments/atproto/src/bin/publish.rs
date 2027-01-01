//! Signs a player in through their browser and publishes a made-up character.
//!
//! Usage: `publish HANDLE LEVEL`

use anyhow::{Context, Result, bail};
use atproto_client::{
    client::{Auth, DPoPAuth},
    com::atproto::repo::{PutRecordRequest, PutRecordResponse, put_record},
};
use atproto_identity::key::{KeyType, generate_key, to_public};
use atproto_oauth::{
    pkce, reqwest,
    resources::pds_resources,
    workflow::{
        OAuthRequest, OAuthRequestState, TokenTypeHint, generate_state, oauth_complete, oauth_init,
        oauth_refresh, oauth_revoke,
    },
};
use chrono::{SecondsFormat, Utc};
use gromnie_atproto_experiment::{
    callback::wait_for_callback,
    profile::{COLLECTION, Profile, record_key, sign},
    server::{CALLBACK_PORT, Server, did, http_client, identities, scope},
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use url::Url;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [handle, level] = args.as_slice() else {
        bail!("usage: publish HANDLE LEVEL");
    };
    let level = level.parse()?;

    let server = Server::load()?;
    let client = server.oauth_client()?;
    let http = http_client()?;
    let player = identities(&http).resolve_verified(handle).await?;
    let pds = (*player.pds_endpoints_validated().first().context("no PDS")?).to_owned();
    println!("{handle} is {} at {pds}", player.id);

    let (_, authority) = pds_resources(&http, &pds).await?;
    let dpop_key = generate_key(KeyType::P256Private)?;
    let (pkce_verifier, code_challenge) = pkce::generate();
    let state = OAuthRequestState {
        state: generate_state(),
        code_challenge,
        scope: scope(),
    };
    let par = oauth_init(&http, &client, &dpop_key, Some(handle), &authority, &state).await?;
    let now = Utc::now();
    let request = OAuthRequest {
        oauth_state: state.state,
        subject: player.id.clone(),
        issuer: authority.issuer.clone(),
        pkce_verifier,
        signing_public_key: to_public(&client.private_signing_key_data)?.to_string(),
        dpop_private_key: dpop_key.to_string(),
        created_at: now,
        expires_at: now + chrono::Duration::seconds(par.expires_in.try_into()?),
    };

    let listener = TcpListener::bind(("127.0.0.1", CALLBACK_PORT)).await?;
    let mut page = Url::parse(&authority.authorization_endpoint)?;
    page.query_pairs_mut()
        .append_pair("client_id", &client.client_id)
        .append_pair("request_uri", &par.request_uri);
    println!("Open this in a browser on this computer:\n{page}");

    let callback = wait_for_callback(&listener, &request.oauth_state).await?;
    if let Some(error) = callback.get("error") {
        bail!("the player wasn't signed in: {error}");
    }
    let code = callback.get("code").context("no code came back")?;
    let issuer = callback.get("iss").map(String::as_str);
    let tokens = oauth_complete(
        &http, &client, &dpop_key, code, &player.id, issuer, &request, &authority,
    )
    .await?;
    println!("Signed in, with the scope {:?}", tokens.scope);

    let mut refresh_token = tokens.refresh_token.context("no refresh token")?;
    let done = async {
        // A server does this for as long as the player stays linked.
        let renewed = oauth_refresh(&http, &client, &dpop_key, &refresh_token, &player).await?;
        println!("Renewed the session without the player");
        if let Some(newer) = renewed.refresh_token {
            refresh_token = newer;
        }
        let auth = Auth::DPoP(DPoPAuth {
            dpop_private_key_data: dpop_key.clone(),
            oauth_access_token: renewed.access_token,
        });
        publish(&http, &auth, &pds, &player.id, &server, level).await
    }
    .await;

    // Also if that failed, or the permission would stay.
    let hint = Some(TokenTypeHint::RefreshToken);
    let revoked = oauth_revoke(&http, &client, &dpop_key, &refresh_token, hint, &authority).await;
    done?;
    revoked?;
    println!("Signed out");
    Ok(())
}

async fn publish(
    http: &reqwest::Client,
    auth: &Auth,
    pds: &str,
    player: &str,
    server: &Server,
    level: u32,
) -> Result<()> {
    let now = Utc::now();
    let profile = Profile {
        character_id: 1342177281,
        name: "Drudge Tester".to_owned(),
        level,
        heritage: "Aluvian".to_owned(),
        gender: "Female".to_owned(),
        title: Some("Adventurer".to_owned()),
        snapshot: now.timestamp().try_into()?,
        taken_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
    };
    let put = async |collection: &str, record: Value| {
        let request = PutRecordRequest {
            repo: player.to_owned(),
            collection: collection.to_owned(),
            record_key: record_key(&did(), profile.character_id),
            validate: false,
            record,
            swap_commit: None,
            swap_record: None,
        };
        put_record(http, auth, pds, request).await
    };

    let record = sign(&profile, player, &did(), &server.record_key()?)?;
    match put(COLLECTION, record).await? {
        PutRecordResponse::StrongRef { uri, .. } => println!("Published {uri}"),
        PutRecordResponse::Error(error) => bail!("couldn't publish: {error:?}"),
    }

    let other = "net.treestats.zefir.other";
    match put(other, json!({"$type": other})).await? {
        PutRecordResponse::Error(error) if error.error.as_deref() == Some("ScopeMissingError") => {
            println!("The PDS refused another type of record, as it should");
            Ok(())
        }
        PutRecordResponse::Error(error) => bail!("refused, but not for the scope: {error:?}"),
        PutRecordResponse::StrongRef { uri, .. } => {
            bail!("the PDS also let the server write {uri}. Delete that record")
        }
    }
}
