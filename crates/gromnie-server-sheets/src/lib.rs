//! Character sheets as AT Protocol records, signed by the server that the character is on.
//!
//! The server makes the whole record and signs it. A site writes it to the repository of the
//! player whose character that is, where anyone can check who signed it.
//!
//! The signature follows the badge.blue attestation draft: it covers the whole record and the
//! DID of the repository that it's in.

mod challenge;
mod keys;
mod registration;
mod reports;

use atproto_attestation::{
    AnyInput, AttestationError, RecordResolver, create_inline_attestation, verify_signature,
};
pub use challenge::Challenge;
use gromnie_server_core::{links::check_did, sheets::Sheet};
pub use keys::{Key, PublicKey};
pub use registration::Registration;
pub use reports::Report;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The type of the record, which is also the name of its collection.
pub const COLLECTION: &str = "net.treestats.zefir.character";
const SIGNATURE_TYPE: &str = "net.treestats.zefir.signature";
/// 1 was the prototype's.
const VERSION: u32 = 2;
/// Where a server's DID document has the key that signs its records.
pub const KEY_ID: &str = "zefir";
/// Where a site takes sheets.
pub const PATH: &str = "/characters";
/// Where it takes reports.
pub const REPORTS_PATH: &str = "/reports";
/// Where it takes registrations.
pub const SERVERS_PATH: &str = "/servers";

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    #[serde(rename = "$type")]
    record_type: String,
    version: u32,
    /// The server's DID.
    server: String,
    /// When the server made this, in seconds since 1970. A player can put an old record back,
    /// and its signature is still right. This tells which one is newer.
    snapshot: u64,
    #[serde(flatten)]
    sheet: Sheet,
}

/// What a server sends to a site.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Submission {
    /// Whose character it is.
    pub did: String,
    /// The record for their repository.
    pub record: Value,
}

/// A sheet that its server signed for the player whose repository it's in. That says nothing
/// about whether the server can be trusted, or whether this is its latest record.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub sheet: Sheet,
    pub snapshot: u64,
    /// The name of the record in its collection.
    pub rkey: String,
}

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("this program doesn't know that kind of record")]
    UnknownFormat,
    #[error("the record can't be read")]
    Unreadable(#[source] serde_json::Error),
    #[error("the player's DID makes no sense")]
    NoDid,
    #[error("the server's key makes no sense")]
    NoKey,
    #[error("the record has something in it that doesn't belong there")]
    Extra,
    #[error("the record is from another server")]
    OtherServer,
    #[error("the record isn't signed once, with the server's key")]
    NotSignedOnce,
    #[error("the signature is wrong")]
    BadSignature(#[source] AttestationError),
}

/// Each character has one record, which is replaced.
pub fn record_key(server: &str, character_id: u32) -> String {
    format!("{server}:{character_id}")
}

fn key_name(server: &str) -> String {
    format!("{server}#{KEY_ID}")
}

/// Sign something for the repository of `did`, as `server`.
fn sign(
    record: impl Serialize + Clone,
    did: &str,
    server: &str,
    key: &Key,
) -> Result<Value, AttestationError> {
    let signature = json!({"$type": SIGNATURE_TYPE, "key": key_name(server)});
    let (record, signature) = (AnyInput::Serialize(record), AnyInput::Serialize(signature));
    create_inline_attestation(record, signature, did, &key.0)
}

/// Check that `server` signed `record` for the repository of `did`, and that there's nothing
/// in it but `known`, which was read from it.
async fn check_signed(
    record: &Value,
    known: impl Serialize,
    did: &str,
    server: &str,
    key: &PublicKey,
) -> Result<(), CheckError> {
    let [signature] = record["signatures"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
    else {
        return Err(CheckError::NotSignedOnce);
    };
    // The library checks that the signature fits the key, not whose key it is.
    if signature["key"] != *key_name(server) {
        return Err(CheckError::NotSignedOnce);
    }
    // Whoever shows this only knows the rest, so nothing else gets published.
    let mut expected = json!(known);
    expected["signatures"] = record["signatures"].clone();
    if *record != expected {
        return Err(CheckError::Extra);
    }
    let input = AnyInput::Serialize(record.clone());
    verify_signature(input, did, signature, key, &NoRecords)
        .await
        .map_err(CheckError::BadSignature)?;
    Ok(())
}

impl Submission {
    /// Sign the sheet of a character of `did` on `server`, which is a DID too.
    pub fn sign(
        sheet: Sheet,
        did: &str,
        server: &str,
        snapshot: u64,
        key: &Key,
    ) -> Result<Self, AttestationError> {
        let record = Record {
            record_type: COLLECTION.into(),
            version: VERSION,
            server: server.into(),
            snapshot,
            sheet,
        };
        let record = sign(record, did, server, key)?;
        let did = did.into();
        Ok(Self { did, record })
    }

    /// Check that `server` signed this, whose key is `key`.
    pub async fn check(&self, server: &str, key: &PublicKey) -> Result<Checked, CheckError> {
        check_did(&self.did).map_err(|_| CheckError::NoDid)?;
        let record = &self.record;
        if record["$type"] != COLLECTION || record["version"] != VERSION {
            return Err(CheckError::UnknownFormat);
        }
        let known = Record::deserialize(record).map_err(CheckError::Unreadable)?;
        if known.server != server {
            return Err(CheckError::OtherServer);
        }
        check_signed(record, &known, &self.did, server, key).await?;
        Ok(Checked {
            rkey: record_key(server, known.sheet.character_id),
            snapshot: known.snapshot,
            sheet: known.sheet,
        })
    }
}

/// Signatures can also be records of their own, which aren't used here.
struct NoRecords;

#[async_trait::async_trait]
impl RecordResolver for NoRecords {
    async fn resolve<T>(&self, _uri: &str) -> anyhow::Result<T>
    where
        T: serde::de::DeserializeOwned + Send,
    {
        anyhow::bail!("signatures in other records aren't supported")
    }

    async fn resolve_pinned<T>(&self, uri: &str, _cid: &str) -> anyhow::Result<T>
    where
        T: serde::de::DeserializeOwned + Send,
    {
        self.resolve(uri).await
    }
}
