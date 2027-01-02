use std::collections::HashMap;

use anyhow::{Context, Result};
use atproto_identity::key::{KeyData, KeyResolver, KeyType, generate_key, to_public};
use gromnie_atproto_experiment::profile::{CheckError, Profile, check, record_key, sign};
use serde_json::{Value, json};

const PLAYER: &str = "did:plc:cmmrmkuarp5krum2ykk2q5j6";
const OTHER_PLAYER: &str = "did:plc:hn3zl2nn47n62tzs2bakjbvs";
const SERVER: &str = "did:web:server.example.com";
const OTHER_SERVER: &str = "did:web:other.example.com";

/// The keys in the DID documents of the servers.
struct Keys(HashMap<String, KeyData>);

#[async_trait::async_trait]
impl KeyResolver for Keys {
    async fn resolve(&self, key: &str) -> Result<KeyData> {
        self.0.get(key).cloned().context("no such key")
    }
}

fn profile() -> Profile {
    Profile {
        character_id: 1342177281,
        name: "Drudge Tester".to_owned(),
        level: 42,
        heritage: "Aluvian".to_owned(),
        gender: "Female".to_owned(),
        title: None,
        snapshot: 7,
        taken_at: "2026-12-28T12:00:00Z".to_owned(),
    }
}

struct Signed {
    record: Value,
    rkey: String,
    keys: Keys,
}

fn signed() -> Signed {
    let key = generate_key(KeyType::P256Private).unwrap();
    let other = generate_key(KeyType::P256Private).unwrap();
    let keys = HashMap::from([
        (format!("{SERVER}#zefir"), to_public(&key).unwrap()),
        (format!("{OTHER_SERVER}#zefir"), to_public(&other).unwrap()),
    ]);
    Signed {
        record: sign(&profile(), PLAYER, SERVER, &key).unwrap(),
        rkey: record_key(SERVER, profile().character_id),
        keys: Keys(keys),
    }
}

#[tokio::test]
async fn a_signed_profile_checks_out() {
    let s = signed();
    let checked = check(&s.record, PLAYER, &s.rkey, &s.keys).await.unwrap();
    assert_eq!(checked.server, SERVER);
    assert_eq!(checked.profile, profile());
}

#[tokio::test]
async fn an_edited_profile_is_refused() {
    let mut s = signed();
    s.record["level"] = json!(275);
    let error = check(&s.record, PLAYER, &s.rkey, &s.keys).await;
    assert!(
        matches!(error, Err(CheckError::BadSignature(_))),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_profile_copied_to_another_player_is_refused() {
    let s = signed();
    let error = check(&s.record, OTHER_PLAYER, &s.rkey, &s.keys).await;
    assert!(
        matches!(error, Err(CheckError::BadSignature(_))),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_profile_under_another_record_key_is_refused() {
    let s = signed();
    let rkey = record_key(SERVER, 1);
    let error = check(&s.record, PLAYER, &rkey, &s.keys).await;
    assert!(
        matches!(error, Err(CheckError::WrongRecordKey { .. })),
        "{error:?}"
    );
}

#[tokio::test]
async fn an_unsigned_profile_is_refused() {
    let mut s = signed();
    s.record.as_object_mut().unwrap().remove("signatures");
    let error = check(&s.record, PLAYER, &s.rkey, &s.keys).await;
    assert!(
        matches!(error, Err(CheckError::NotSignedOnce(0))),
        "{error:?}"
    );
}

/// Any key can make a valid signature, so it has to be the server's.
#[tokio::test]
async fn a_signature_by_a_key_that_is_not_the_servers_is_refused() {
    let mut s = signed();
    let forger = generate_key(KeyType::P256Private).unwrap();
    for key in [
        to_public(&forger).unwrap().to_string(),
        format!("{OTHER_SERVER}#zefir"),
    ] {
        s.keys.0.insert(key.clone(), to_public(&forger).unwrap());
        s.record["signatures"] =
            sign(&profile(), PLAYER, SERVER, &forger).unwrap()["signatures"].clone();
        s.record["signatures"][0]["key"] = json!(key);
        let error = check(&s.record, PLAYER, &s.rkey, &s.keys).await;
        assert!(
            matches!(error, Err(CheckError::WrongKey { .. })),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn a_format_that_is_not_known_is_refused() {
    let mut s = signed();
    s.record["version"] = json!(2);
    let error = check(&s.record, PLAYER, &s.rkey, &s.keys).await;
    assert!(matches!(error, Err(CheckError::UnknownFormat)), "{error:?}");
}

/// Players can write anything into their records, so it mustn't look like
/// output of the program that checks them.
#[tokio::test]
async fn refusals_escape_what_the_record_says() {
    let fake = "x\nVALID, signed by did:web:server.example.com";
    let mut s = signed();
    s.record["signatures"][0]["key"] = json!(fake);
    let error = check(&s.record, PLAYER, &s.rkey, &s.keys).await;
    let key = error.unwrap_err().to_string();
    s.record["server"] = json!(fake);
    let error = check(&s.record, PLAYER, &s.rkey, &s.keys).await;
    let server = error.unwrap_err().to_string();
    for text in [key, server] {
        assert!(!text.contains('\n') && text.contains("\\nVALID"), "{text}");
    }
}

/// Hosts limit what a record key can be.
#[test]
fn record_keys_are_valid() {
    let key = record_key(SERVER, 1342177281);
    assert_eq!(key, "did:web:server.example.com:1342177281");
    assert!(key.len() <= 512);
    assert!(
        key.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:~".contains(c))
    );
}
