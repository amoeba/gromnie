//! What stands in for a game server: its address, its keys and its web client.

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use atproto_identity::{
    egress::public_resolver,
    key::{KeyData, KeyType, generate_key, identify_key, to_public},
    resolve::{HickoryDnsResolver, InnerIdentityResolver},
};
use atproto_oauth::{jwk, reqwest, workflow::OAuthClient};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::profile::{COLLECTION, KEY_ID};

/// Serves the public files of [`Server::public_files`], and passes players who
/// come back from signing in on to [`CALLBACK_PORT`] on their own computer.
pub const HOST: &str = "proto.pds.treestats.net";
pub const CALLBACK_PORT: u16 = 8765;

/// Players only let the server write records of this one type.
pub fn scope() -> String {
    format!("atproto repo:{COLLECTION}")
}

pub fn did() -> String {
    format!("did:web:{HOST}")
}

/// Private keys, so never print this.
#[derive(Serialize, Deserialize)]
pub struct Server {
    /// Proves to a PDS that it's this server that asks.
    client_key: String,
    /// Signs records.
    record_key: String,
}

impl Server {
    pub fn generate() -> Result<Self> {
        Ok(Self {
            client_key: generate_key(KeyType::P256Private)?.to_string(),
            record_key: generate_key(KeyType::P256Private)?.to_string(),
        })
    }

    pub fn path() -> Result<PathBuf> {
        let home = std::env::var_os("HOME").context("HOME isn't set")?;
        Ok(PathBuf::from(home).join(".config/gromnie-atproto-test/server.json"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        let text = std::fs::read(&path)
            .with_context(|| format!("couldn't read {}. Run setup first", path.display()))?;
        Ok(serde_json::from_slice(&text)?)
    }

    pub fn record_key(&self) -> Result<KeyData> {
        Ok(identify_key(&self.record_key)?)
    }

    pub fn oauth_client(&self) -> Result<OAuthClient> {
        Ok(OAuthClient {
            redirect_uri: format!("https://{HOST}/callback"),
            client_id: format!("https://{HOST}/client-metadata.json"),
            private_signing_key_data: identify_key(&self.client_key)?,
        })
    }

    /// The files that [`HOST`] serves, with their paths.
    pub fn public_files(&self) -> Result<[(&'static str, Value); 2]> {
        let client = self.oauth_client()?;
        let metadata = json!({
            "client_id": client.client_id,
            "client_name": "gromnie-server experiment",
            "client_uri": format!("https://{HOST}"),
            "application_type": "web",
            "redirect_uris": [client.redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "scope": scope(),
            "dpop_bound_access_tokens": true,
            "token_endpoint_auth_method": "private_key_jwt",
            "token_endpoint_auth_signing_alg": "ES256",
            "jwks": {"keys": [jwk::generate(&client.private_signing_key_data)?]},
        });

        let did = did();
        let public = to_public(&self.record_key()?)?.to_string();
        let multibase = public
            .strip_prefix("did:key:")
            .context("the public key has an unexpected form")?;
        let document = json!({
            "@context": ["https://www.w3.org/ns/did/v1", "https://w3id.org/security/multikey/v1"],
            "id": did,
            "verificationMethod": [{
                "id": format!("{did}#{KEY_ID}"),
                "type": "Multikey",
                "controller": did,
                "publicKeyMultibase": multibase,
            }],
        });
        let files = [
            ("client-metadata.json", metadata),
            (".well-known/did.json", document),
        ];
        // A mistake here would publish a private key.
        let text = serde_json::to_string(&files)?;
        for private in [&self.client_key, &self.record_key] {
            let bare = private.trim_start_matches("did:key:");
            ensure!(!text.contains(bare), "a private key is in the public files");
        }
        ensure!(
            !text.contains("\"d\":"),
            "a private JWK is in the public files"
        );
        Ok(files)
    }
}

/// Players choose which hosts this talks to, so it refuses private addresses
/// and redirects. A proxy would look the addresses up itself.
pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("gromnie-atproto-experiment")
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(public_resolver()))
        .no_proxy()
        .build()?)
}

pub fn identities(http: &reqwest::Client) -> InnerIdentityResolver {
    InnerIdentityResolver {
        dns_resolver: Arc::new(HickoryDnsResolver::create_resolver(&[])),
        http_client: http.clone(),
        plc_hostname: "plc.directory".to_owned(),
    }
}
