//! Login tickets, which the client can send in place of a password.
//!
//! Something else decides who gets one, such as a website where players sign in. It signs
//! them with its private key, and the server only has the public one. So the server doesn't
//! have to ask anybody, and nobody can make tickets with what's on it.
//!
//! A ticket says who someone is, by their DID, and which account they want to play on or
//! create. Whether that's theirs is up to the server, see `links`.
//!
//! A ticket is base64url, without padding, of all this:
//!   version (1 byte) | 1 to create the account, or else 0 (1 byte) | when it expires (8, big-endian Unix time in seconds) | id (16 random
//!   bytes) | server (length in 1 byte, UTF-8) | account (the same) | DID (the same) |
//!   Ed25519 signature (64)
//! The signature is of `CONTEXT` and everything before it.

use std::sync::Arc;

use base64ct::{Base64UrlUnpadded, Encoding};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::links::check_did;

/// Keeps a signature for something else from counting as a ticket.
const CONTEXT: &[u8] = b"gromnie login ticket\0";
const VERSION: u8 = 2;
const ID_BYTES: usize = 16;

/// The furthest that a ticket's end can be from now. Whoever makes them decides, but the
/// server has to remember used ones until then.
pub const MAX_SECONDS: u64 = 5 * 60;

/// What a ticket says.
#[derive(Clone, Debug, PartialEq)]
pub struct Ticket {
    id: [u8; ID_BYTES],
    server: String,
    account: String,
    did: String,
    expires: u64,
    /// Whether it makes the account if there's none.
    creates: bool,
}

impl Ticket {
    /// Let `did` log in to their `account` on `server` once, until `expires`, in seconds since
    /// 1970.
    pub fn new(server: &str, account: &str, did: &str, expires: u64) -> Result<Self, String> {
        for (what, name) in [("server", server), ("account", account)] {
            if name.is_empty() || name.len() > usize::from(u8::MAX) {
                return Err(format!("the {what}'s name needs 1 to {} bytes", u8::MAX));
            }
        }
        check_did(did)?;
        let mut id = [0; ID_BYTES];
        getrandom::fill(&mut id).map_err(|err| format!("no random numbers: {err}"))?;
        Ok(Self {
            id,
            server: server.into(),
            account: account.into(),
            did: did.into(),
            expires,
            creates: false,
        })
    }

    /// Also create the account, if there's none with that name. If it's theirs already, this
    /// changes nothing.
    pub fn creating(self) -> Self {
        Self {
            creates: true,
            ..self
        }
    }

    pub(crate) fn creates(&self) -> bool {
        self.creates
    }

    pub fn account(&self) -> &str {
        &self.account
    }

    pub(crate) fn did(&self) -> &str {
        &self.did
    }

    /// Different for each ticket.
    pub(crate) fn id(&self) -> String {
        Base64UrlUnpadded::encode_string(&self.id)
    }

    pub(crate) fn expires(&self) -> f64 {
        self.expires as f64
    }

    /// Fails if a name is too long.
    fn to_bytes(&self) -> Option<Vec<u8>> {
        let mut bytes = vec![VERSION, self.creates.into()];
        bytes.extend(self.expires.to_be_bytes());
        bytes.extend(self.id);
        for name in [&self.server, &self.account, &self.did] {
            bytes.push(u8::try_from(name.len()).ok()?);
            bytes.extend(name.as_bytes());
        }
        Some(bytes)
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&[version, creates], rest) = bytes.split_first_chunk()?;
        if version != VERSION {
            return None;
        }
        let creates = match creates {
            0 => false,
            1 => true,
            _ => return None,
        };
        let (expires, rest) = rest.split_first_chunk()?;
        let (id, rest) = rest.split_first_chunk()?;
        let (server, rest) = split_name(rest)?;
        let (account, rest) = split_name(rest)?;
        let (did, rest) = split_name(rest)?;
        check_did(&did).ok()?;
        rest.is_empty().then_some(Self {
            id: *id,
            server,
            account,
            did,
            expires: u64::from_be_bytes(*expires),
            creates,
        })
    }
}

fn split_name(bytes: &[u8]) -> Option<(String, &[u8])> {
    let (&length, rest) = bytes.split_first()?;
    let (name, rest) = rest.split_at_checked(length.into())?;
    Some((String::from_utf8(name.into()).ok()?, rest))
}

fn signed(ticket: &[u8]) -> Vec<u8> {
    [CONTEXT, ticket].concat()
}

/// The private key that signs tickets. Whoever has it can log in to any account
/// that's linked to an identity.
pub struct TicketKey(SigningKey);

impl TicketKey {
    pub fn generate() -> Result<Self, String> {
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).map_err(|err| format!("no random numbers: {err}"))?;
        Ok(Self(SigningKey::from_bytes(&secret)))
    }

    /// Read what `secret` returned.
    pub fn from_secret(text: &str) -> Result<Self, String> {
        let secret = decode_key(text).ok_or("that's no private key for tickets")?;
        Ok(Self(SigningKey::from_bytes(&secret)))
    }

    pub fn secret(&self) -> String {
        Base64UrlUnpadded::encode_string(self.0.as_bytes())
    }

    /// The public key, for `TicketChecker`.
    pub fn public(&self) -> String {
        Base64UrlUnpadded::encode_string(self.0.verifying_key().as_bytes())
    }

    pub fn sign(&self, ticket: &Ticket) -> Result<String, String> {
        let mut bytes = ticket.to_bytes().ok_or("a name is too long")?;
        let signature = self.0.sign(&signed(&bytes));
        bytes.extend(signature.to_bytes());
        Ok(Base64UrlUnpadded::encode_string(&bytes))
    }
}

fn decode_key(text: &str) -> Option<[u8; 32]> {
    let bytes = Base64UrlUnpadded::decode_vec(text.trim()).ok()?;
    bytes.try_into().ok()
}

/// Why a ticket doesn't count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BadTicket {
    Malformed,
    WrongSignature,
    OtherServer,
    OtherAccount,
    Expired,
    LastsTooLong,
}

impl BadTicket {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::WrongSignature => "wrong signature",
            Self::OtherServer => "for another server",
            Self::OtherAccount => "for another account",
            Self::Expired => "expired",
            Self::LastsTooLong => "lasts too long",
        }
    }
}

/// What a server lets people log in with.
#[derive(Clone)]
pub struct Logins {
    pub passwords: bool,
    pub tickets: Option<Arc<TicketChecker>>,
}

impl Default for Logins {
    fn default() -> Self {
        Self {
            passwords: true,
            tickets: None,
        }
    }
}

/// Checks tickets for a server.
pub struct TicketChecker {
    server: String,
    keys: Vec<VerifyingKey>,
}

impl TicketChecker {
    /// `server` is the name that the tickets have for this one, and `keys` the public keys of
    /// whoever makes them. More than one lets them change theirs while people log in.
    pub fn new<T: AsRef<str>>(
        server: &str,
        keys: impl IntoIterator<Item = T>,
    ) -> Result<Self, String> {
        if server.is_empty() {
            return Err("the server needs a name for tickets".into());
        }
        let read = |key: T| {
            let key = VerifyingKey::from_bytes(&decode_key(key.as_ref())?).ok()?;
            // With a weak key, others could make tickets.
            (!key.is_weak()).then_some(key)
        };
        let keys: Option<Vec<_>> = keys.into_iter().map(read).collect();
        let keys = keys.filter(|keys| !keys.is_empty());
        Ok(Self {
            server: server.into(),
            keys: keys.ok_or("that's no public key for tickets")?,
        })
    }

    /// Check everything but whether the ticket was used before, and whether the account is
    /// theirs. `account` is what the
    /// client calls the account. That can be in lowercase, so use the ticket's.
    pub(crate) fn check(&self, ticket: &str, account: &str, now: f64) -> Result<Ticket, BadTicket> {
        let bytes = Base64UrlUnpadded::decode_vec(ticket).map_err(|_| BadTicket::Malformed)?;
        let (bytes, signature) = bytes.split_last_chunk().ok_or(BadTicket::Malformed)?;
        let ticket = Ticket::from_bytes(bytes).ok_or(BadTicket::Malformed)?;
        let (signed, signature) = (signed(bytes), Signature::from_bytes(signature));
        let made_with = |key: &VerifyingKey| key.verify_strict(&signed, &signature).is_ok();
        if !self.keys.iter().any(made_with) {
            return Err(BadTicket::WrongSignature);
        }
        if ticket.server != self.server {
            return Err(BadTicket::OtherServer);
        }
        if !ticket.account.eq_ignore_ascii_case(account) {
            return Err(BadTicket::OtherAccount);
        }
        if ticket.expires() <= now {
            return Err(BadTicket::Expired);
        }
        if ticket.expires() > now + MAX_SECONDS as f64 {
            return Err(BadTicket::LastsTooLong);
        }
        Ok(ticket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DID: &str = "did:web:bob.example.org";
    const NOW: f64 = 1_700_000_000.0;

    fn ticket(server: &str, account: &str, seconds: u64) -> Ticket {
        Ticket::new(server, account, DID, NOW as u64 + seconds).unwrap()
    }

    #[test]
    fn says_why_a_ticket_does_not_count() {
        let key = TicketKey::generate().unwrap();
        let checker = TicketChecker::new("here", [key.public()]).unwrap();
        let check = |ticket: &Ticket| checker.check(&key.sign(ticket).unwrap(), "bob", NOW);

        for account in ["bob", "Bob"] {
            for seconds in [1, MAX_SECONDS] {
                let good = ticket("here", account, seconds);
                assert_eq!(check(&good), Ok(good));
            }
        }
        for (bad, why) in [
            (ticket("there", "bob", 60), BadTicket::OtherServer),
            (ticket("here", "ann", 60), BadTicket::OtherAccount),
            (ticket("here", "bob", 0), BadTicket::Expired),
            (
                ticket("here", "bob", MAX_SECONDS + 1),
                BadTicket::LastsTooLong,
            ),
        ] {
            assert_eq!(check(&bad), Err(why));
        }
    }

    #[test]
    fn every_byte_counts() {
        let key = TicketKey::generate().unwrap();
        let checker = TicketChecker::new("here", [key.public()]).unwrap();
        let good = key.sign(&ticket("here", "bob", 60)).unwrap();
        let bytes = Base64UrlUnpadded::decode_vec(&good).unwrap();
        for at in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[at] ^= 1;
            let changed = Base64UrlUnpadded::encode_string(&changed);
            let why = checker.check(&changed, "bob", NOW).unwrap_err();
            assert!(matches!(
                why,
                BadTicket::Malformed | BadTicket::WrongSignature
            ));
            let short = Base64UrlUnpadded::encode_string(&bytes[..at]);
            assert!(checker.check(&short, "bob", NOW).is_err());
        }
    }

    /// For a while, tickets come with both.
    #[test]
    fn keys_can_be_replaced() {
        let [old, new, other] = [(); 3].map(|()| TicketKey::generate().unwrap());
        let checker = TicketChecker::new("here", [old.public(), new.public()]).unwrap();
        let ticket = ticket("here", "bob", 60);
        let check = |key: &TicketKey| checker.check(&key.sign(&ticket).unwrap(), "bob", NOW);
        assert!(check(&old).is_ok() && check(&new).is_ok());
        assert_eq!(check(&other), Err(BadTicket::WrongSignature));
        assert!(TicketChecker::new("here", [&old.public(), "x"]).is_err());
        assert!(TicketChecker::new("here", [""; 0]).is_err());
    }

    /// Whoever else makes tickets has to make the same.
    #[test]
    fn the_format_stays_the_same() {
        let key = TicketKey::from_secret("AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE").unwrap();
        let ticket = Ticket {
            id: [2; ID_BYTES],
            server: "here".into(),
            account: "bob".into(),
            did: DID.into(),
            expires: 1_700_000_060,
            creates: true,
        };
        let signed = key.sign(&ticket).unwrap();
        let bytes = Base64UrlUnpadded::decode_vec(&signed).unwrap();
        let start = b"\x02\x01\0\0\0\0\x65\x53\xf1\x3c\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x04here\x03bob\x17did:web:bob.example.org";
        assert_eq!(bytes[..bytes.len() - 64], start[..]);
        let checker = TicketChecker::new("here", [key.public()]).unwrap();
        assert_eq!(checker.check(&signed, "bob", NOW), Ok(ticket));
    }

    #[test]
    fn keys_can_be_stored() {
        let key = TicketKey::generate().unwrap();
        let again = TicketKey::from_secret(&format!("{}\n", key.secret())).unwrap();
        assert_eq!(again.public(), key.public());
        assert_ne!(TicketKey::generate().unwrap().public(), key.public());
        for wrong in ["", "x", "AQEB"] {
            assert!(TicketKey::from_secret(wrong).is_err());
            assert!(TicketChecker::new("here", [wrong]).is_err());
        }
        // The key of a point that anyone can sign for
        let weak = Base64UrlUnpadded::encode_string(&[0; 32]);
        assert!(TicketChecker::new("here", [&weak]).is_err());
        assert!(TicketChecker::new("", [key.public()]).is_err());
    }

    #[test]
    fn names_have_to_fit() {
        assert!(Ticket::new("", "bob", DID, 1).is_err());
        assert!(Ticket::new("here", "", DID, 1).is_err());
        assert!(Ticket::new("here", &"a".repeat(256), DID, 1).is_err());
        assert!(Ticket::new("here", &"a".repeat(255), DID, 1).is_ok());
        assert!(Ticket::new("here", "bob", "bob.example.org", 1).is_err());
    }
}
