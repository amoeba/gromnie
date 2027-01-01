//! The profile record, and how a server signs it.
//!
//! The signature follows the badge.blue attestation draft: it covers the whole
//! record and the DID of the repository that it's in.

use anyhow::Context;
use async_trait::async_trait;
use atproto_attestation::{
    AnyInput, AttestationError, RecordResolver, create_inline_attestation, verify_signature,
};
use atproto_identity::key::{KeyData, KeyResolver};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The type of the record, which is also the name of its collection.
pub const COLLECTION: &str = "net.treestats.zefir.character";
const SIGNATURE_TYPE: &str = "net.treestats.zefir.signature";
const VERSION: u32 = 1;

/// Where a server's DID document has the key that signs its records.
pub const KEY_ID: &str = "zefir";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    /// The character's ID on its server.
    pub character_id: u32,
    pub name: String,
    pub level: u32,
    pub heritage: String,
    pub gender: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Goes up with every record that the server signs for the character. A
    /// player can put an old record back, and its signature is still right.
    pub snapshot: u64,
    pub taken_at: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    #[serde(rename = "$type")]
    record_type: String,
    version: u32,
    /// The server's DID.
    server: String,
    #[serde(flatten)]
    profile: Profile,
}

/// A profile that its server signed for the player whose repository it's in.
/// That says nothing about whether the server can be trusted, or whether this
/// is its latest record.
#[derive(Debug, PartialEq, Eq)]
pub struct Checked {
    pub server: String,
    pub profile: Profile,
}

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("this isn't a character record that this program knows")]
    UnknownFormat,
    #[error("the record can't be read")]
    Unreadable(#[source] serde_json::Error),
    #[error("the record belongs under the key {expected:?}, not {found:?}")]
    WrongRecordKey { expected: String, found: String },
    #[error("the record has {0} signatures, not one")]
    NotSignedOnce(usize),
    #[error("the record is signed with {found:?}, not with the server's key {expected:?}")]
    WrongKey { expected: String, found: String },
    #[error("the signature is wrong")]
    BadSignature(#[source] AttestationError),
}

/// Each character has one record, which the server replaces.
pub fn record_key(server: &str, character_id: u32) -> String {
    format!("{server}:{character_id}")
}

fn server_key(server: &str) -> String {
    format!("{server}#{KEY_ID}")
}

/// The signed record for the repository of `player`, a DID.
pub fn sign(
    profile: &Profile,
    player: &str,
    server: &str,
    key: &KeyData,
) -> Result<Value, AttestationError> {
    let record = Record {
        record_type: COLLECTION.to_owned(),
        version: VERSION,
        server: server.to_owned(),
        profile: profile.clone(),
    };
    let signature = json!({"$type": SIGNATURE_TYPE, "key": server_key(server)});
    create_inline_attestation(
        AnyInput::Serialize(record),
        AnyInput::Serialize(signature),
        player,
        key,
    )
}

/// Check a record from the repository of `player`, a DID.
pub async fn check(
    record: &Value,
    player: &str,
    rkey: &str,
    keys: &impl KeyResolver,
) -> Result<Checked, CheckError> {
    if record["$type"] != COLLECTION || record["version"] != VERSION {
        return Err(CheckError::UnknownFormat);
    }
    let Record {
        server, profile, ..
    } = Record::deserialize(record).map_err(CheckError::Unreadable)?;

    let expected = record_key(&server, profile.character_id);
    if rkey != expected {
        return Err(CheckError::WrongRecordKey {
            expected,
            found: rkey.to_owned(),
        });
    }

    let signatures = record["signatures"].as_array();
    let signature = match signatures.map(Vec::as_slice) {
        Some([signature]) => signature,
        signatures => return Err(CheckError::NotSignedOnce(signatures.map_or(0, <[_]>::len))),
    };
    // The library checks that the signature fits the key, not whose key it is.
    let expected = server_key(&server);
    if signature["key"] != *expected {
        return Err(CheckError::WrongKey {
            expected,
            found: signature["key"].as_str().unwrap_or("nothing").to_owned(),
        });
    }
    let input = AnyInput::Serialize(record.clone());
    verify_signature(input, player, signature, keys, &NoRecords)
        .await
        .map_err(CheckError::BadSignature)?;
    Ok(Checked { server, profile })
}

/// Signatures can also be records of their own, which aren't used here.
struct NoRecords;

#[async_trait]
impl RecordResolver for NoRecords {
    async fn resolve<T>(&self, _uri: &str) -> anyhow::Result<T>
    where
        T: serde::de::DeserializeOwned + Send,
    {
        None.context("signatures in other records aren't supported")
    }

    async fn resolve_pinned<T>(&self, uri: &str, _cid: &str) -> anyhow::Result<T>
    where
        T: serde::de::DeserializeOwned + Send,
    {
        self.resolve(uri).await
    }
}
