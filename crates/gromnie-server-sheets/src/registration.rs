//! What a server sends to be listed on a site, or to change how it's listed.

use atproto_attestation::AttestationError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CheckError, Key, PublicKey, check_signed, sign};

const TYPE: &str = "net.treestats.zefir.registration";
const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    /// The site that it's for, such as https://zefir.treestats.net. It doesn't count elsewhere.
    pub site: String,
    /// What players call the server.
    pub name: String,
    /// Where clients find it.
    pub host: String,
    pub port: u16,
    /// When the server made this, in seconds since 1970. A newer one replaces it.
    pub snapshot: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Whole {
    #[serde(rename = "$type")]
    record_type: String,
    version: u32,
    /// The server's public key, which is who it is.
    key: String,
    #[serde(flatten)]
    registration: Registration,
}

/// It has no other DID before it's registered.
fn did(key: &str) -> String {
    format!("did:key:{key}")
}

impl Registration {
    pub fn sign(self, key: &Key) -> Result<Value, SignError> {
        let public = key.public().map_err(SignError::Key)?.to_string();
        let did = did(&public);
        let whole = Whole {
            record_type: TYPE.into(),
            version: VERSION,
            key: public,
            registration: self,
        };
        Ok(sign(whole, &did, &did, key)?)
    }

    /// Read what `sign` returned. The key is that of whoever signed it.
    pub async fn check(signed: &Value) -> Result<(Self, PublicKey), CheckError> {
        if signed["$type"] != TYPE || signed["version"] != VERSION {
            return Err(CheckError::UnknownFormat);
        }
        let whole = Whole::deserialize(signed).map_err(CheckError::Unreadable)?;
        let key = PublicKey::parse(&whole.key).map_err(|_| CheckError::NoKey)?;
        let did = did(&whole.key);
        check_signed(signed, &whole, &did, &did, &key).await?;
        Ok((whole.registration, key))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SignError {
    #[error("{0}")]
    Key(String),
    #[error(transparent)]
    Signature(#[from] AttestationError),
}
