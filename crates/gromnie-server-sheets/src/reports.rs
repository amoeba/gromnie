//! What a server tells a site about itself, now and then.

use atproto_attestation::AttestationError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CheckError, Key, PublicKey, check_signed, sign};

/// Sheets are signed with the same key, and one can't pass for the other.
const TYPE: &str = "net.treestats.zefir.report";
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// When its world began, in seconds since 1970. Sheets from before that are of characters
    /// that don't exist anymore.
    pub since: u64,
    /// How many accounts it has, if it tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<u64>,
    /// When it made this, in seconds since 1970. A newer one replaces it.
    pub snapshot: u64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Whole {
    #[serde(rename = "$type")]
    record_type: String,
    version: u32,
    /// The server's DID.
    server: String,
    #[serde(flatten)]
    report: Report,
}

impl Report {
    /// Sign this as `server`, a DID.
    pub fn sign(self, server: &str, key: &Key) -> Result<Value, AttestationError> {
        let whole = Whole {
            record_type: TYPE.into(),
            version: VERSION,
            server: server.into(),
            report: self,
        };
        // It isn't in any repository. That would be the server's.
        sign(whole, server, server, key)
    }

    /// Read what `sign` returned, and check that `server` signed it, whose key is `key`.
    pub async fn check(signed: &Value, server: &str, key: &PublicKey) -> Result<Self, CheckError> {
        if signed["$type"] != TYPE || signed["version"] != VERSION {
            return Err(CheckError::UnknownFormat);
        }
        let whole = Whole::deserialize(signed).map_err(CheckError::Unreadable)?;
        if whole.server != server {
            return Err(CheckError::OtherServer);
        }
        check_signed(signed, &whole, server, server, key).await?;
        Ok(whole.report)
    }
}
