//! Signs a player in through their browser and publishes a made-up character.
//!
//! Usage: `publish HANDLE LEVEL`

use std::collections::HashMap;

use anyhow::{Context, Result, bail, ensure};
use atproto_client::{
    client::{Auth, DPoPAuth},
    com::atproto::repo::{PutRecordRequest, PutRecordResponse, put_record},
};
use atproto_identity::key::{KeyType, generate_key, to_public};
use atproto_oauth::{
    pkce,
    resources::pds_resources,
    workflow::{
        OAuthRequest, OAuthRequestState, TokenTypeHint, generate_state, oauth_complete, oauth_init,
        oauth_refresh, oauth_revoke,
    },
};
use chrono::{SecondsFormat, Utc};
use gromnie_atproto_experiment::{
    profile::{COLLECTION, Profile, record_key, sign},
    server::{CALLBACK_PORT, Server, did, http_client, identities, scope},
};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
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

    // A server does this for as long as the player stays linked.
    let refresh_token = tokens.refresh_token.context("no refresh token")?;
    let tokens = oauth_refresh(&http, &client, &dpop_key, &refresh_token, &player).await?;
    println!("Renewed the session without the player");

    let auth = Auth::DPoP(DPoPAuth {
        dpop_private_key_data: dpop_key.clone(),
        oauth_access_token: tokens.access_token.clone(),
    });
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
    let record = sign(&profile, &player.id, &did(), &server.record_key()?)?;
    let put = |collection: &str| PutRecordRequest {
        repo: player.id.clone(),
        collection: collection.to_owned(),
        record_key: record_key(&did(), profile.character_id),
        validate: false,
        record: record.clone(),
        swap_commit: None,
        swap_record: None,
    };
    match put_record::<Value>(&http, &auth, &pds, put(COLLECTION)).await? {
        PutRecordResponse::StrongRef { uri, .. } => println!("Published {uri}"),
        PutRecordResponse::Error(error) => bail!("couldn't publish: {error:?}"),
    }

    let other = put_record::<Value>(&http, &auth, &pds, put("net.treestats.ac.other")).await;
    ensure!(
        !matches!(other, Ok(PutRecordResponse::StrongRef { .. })),
        "the PDS also let the server write records of another type"
    );
    println!("Another type of record was refused, as it should be: {other:?}");

    let token = tokens.refresh_token.context("no refresh token")?;
    let hint = Some(TokenTypeHint::RefreshToken);
    oauth_revoke(&http, &client, &dpop_key, &token, hint, &authority).await?;
    println!("Signed out");
    Ok(())
}

/// Wait for the player's browser to come back, with the `state` of this login.
async fn wait_for_callback(listener: &TcpListener, state: &str) -> Result<HashMap<String, String>> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut buffer = vec![0; 8192];
        let length = stream.read(&mut buffer).await?;
        let request = String::from_utf8_lossy(&buffer[..length]);
        let query = request
            .split_whitespace()
            .nth(1)
            .and_then(|path| Url::parse("http://localhost").ok()?.join(path).ok())
            .filter(|url| url.path() == "/callback")
            .map(|url| url.query_pairs().into_owned().collect::<HashMap<_, _>>())
            .filter(|query| query.get("state").is_some_and(|found| found == state));
        let (status, text) = match query {
            Some(_) => ("200 OK", "Done. You can close this page."),
            None => ("400 Bad Request", "This isn't the login that was started."),
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        // The browser may be gone already.
        let _ = stream.write_all(answer.as_bytes()).await;
        if let Some(query) = query {
            return Ok(query);
        }
    }
}
