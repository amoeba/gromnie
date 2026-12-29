//! The key that a server signs sheets with. It's another one than for tickets, as AT Protocol
//! doesn't use Ed25519.

use atproto_identity::key::{KeyData, KeyResolver, KeyType, generate_key, identify_key, to_public};

const PREFIX: &str = "did:key:";

/// The private key.
pub struct Key(pub(crate) KeyData);

/// The public key, as in a DID document's `publicKeyMultibase`.
#[derive(Clone)]
pub struct PublicKey(pub(crate) KeyData);

impl Key {
    pub fn generate() -> Result<Self, String> {
        let key = generate_key(KeyType::P256Private);
        Ok(Self(
            key.map_err(|err| format!("couldn't make a key: {err}"))?,
        ))
    }

    /// Read what `secret` returned.
    pub fn from_secret(text: &str) -> Result<Self, String> {
        // The library's error could quote it.
        match identify_key(text.trim()) {
            Ok(key) if *key.key_type() == KeyType::P256Private => Ok(Self(key)),
            _ => Err("that's no private key for character sheets".into()),
        }
    }

    pub fn secret(&self) -> String {
        self.0.to_string()
    }

    pub fn public(&self) -> Result<PublicKey, String> {
        let key = to_public(&self.0);
        Ok(PublicKey(key.map_err(|_| "the key is damaged")?))
    }
}

impl PublicKey {
    /// Read what `to_string` returned.
    pub fn parse(text: &str) -> Result<Self, String> {
        match identify_key(&format!("{PREFIX}{text}")) {
            Ok(key) if *key.key_type() == KeyType::P256Public => Ok(Self(key)),
            _ => Err(format!("{text:?} is no public key for character sheets")),
        }
    }
}

impl std::fmt::Display for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.to_string().trim_start_matches(PREFIX))
    }
}

/// `check` has seen to it that this is the key that the record names.
#[async_trait::async_trait]
impl KeyResolver for PublicKey {
    async fn resolve(&self, _name: &str) -> anyhow::Result<KeyData> {
        Ok(self.0.clone())
    }
}
