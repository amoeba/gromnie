//! Login tickets, which the client can send in place of a password.
//!
//! Something else decides who gets one, such as a website where players sign in. It signs
//! them with its private key, and the server only has the public one. So the server doesn't
//! have to ask anybody, and nobody can make tickets with what's on it.
//!
//! A ticket is base64url, without padding, of all this:
//!   version (1 byte) | when it expires (8, big-endian Unix time in seconds) | id (16 random
//!   bytes) | server (length in 1 byte, UTF-8) | account (the same) | Ed25519 signature (64)
//! The signature is of `CONTEXT` and everything before it.

use base64ct::{Base64UrlUnpadded, Encoding};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

/// Keeps a signature for something else from counting as a ticket.
const CONTEXT: &[u8] = b"gromnie login ticket\0";
const VERSION: u8 = 1;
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
    expires: u64,
}

impl Ticket {
    /// Let someone log in to `account` on `server` once, until `expires`, in seconds since
    /// 1970.
    pub fn new(server: &str, account: &str, expires: u64) -> Result<Self, String> {
        for (what, name) in [("server", server), ("account", account)] {
            if name.is_empty() || name.len() > usize::from(u8::MAX) {
                return Err(format!("the {what}'s name needs 1 to {} bytes", u8::MAX));
            }
        }
        let mut id = [0; ID_BYTES];
        getrandom::fill(&mut id).map_err(|err| format!("no random numbers: {err}"))?;
        Ok(Self {
            id,
            server: server.into(),
            account: account.into(),
            expires,
        })
    }

    pub fn account(&self) -> &str {
        &self.account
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
        let mut bytes = vec![VERSION];
        bytes.extend(self.expires.to_be_bytes());
        bytes.extend(self.id);
        for name in [&self.server, &self.account] {
            bytes.push(u8::try_from(name.len()).ok()?);
            bytes.extend(name.as_bytes());
        }
        Some(bytes)
    }

    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (&version, rest) = bytes.split_first()?;
        if version != VERSION {
            return None;
        }
        let (expires, rest) = rest.split_first_chunk()?;
        let (id, rest) = rest.split_first_chunk()?;
        let (server, rest) = split_name(rest)?;
        let (account, rest) = split_name(rest)?;
        rest.is_empty().then_some(Self {
            id: *id,
            server,
            account,
            expires: u64::from_be_bytes(*expires),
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

/// The private key that signs tickets. Whoever has it can log in to any account.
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

/// Checks tickets for a server.
pub struct TicketChecker {
    server: String,
    key: VerifyingKey,
}

impl TicketChecker {
    /// `server` is the name that the tickets have for this one, and `key` the public key of
    /// whoever makes them.
    pub fn new(server: &str, key: &str) -> Result<Self, String> {
        if server.is_empty() {
            return Err("the server needs a name for tickets".into());
        }
        let key = decode_key(key).and_then(|key| VerifyingKey::from_bytes(&key).ok());
        // With a weak key, others could make tickets.
        let key = key.filter(|key| !key.is_weak());
        Ok(Self {
            server: server.into(),
            key: key.ok_or("that's no public key for tickets")?,
        })
    }

    /// Check everything but whether the ticket was used before. `account` is what the
    /// client calls the account. That can be in lowercase, so use the ticket's.
    pub(crate) fn check(&self, ticket: &str, account: &str, now: f64) -> Result<Ticket, BadTicket> {
        let bytes = Base64UrlUnpadded::decode_vec(ticket).map_err(|_| BadTicket::Malformed)?;
        let (bytes, signature) = bytes.split_last_chunk().ok_or(BadTicket::Malformed)?;
        let ticket = Ticket::from_bytes(bytes).ok_or(BadTicket::Malformed)?;
        self.key
            .verify_strict(&signed(bytes), &Signature::from_bytes(signature))
            .map_err(|_| BadTicket::WrongSignature)?;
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

    const NOW: f64 = 1_700_000_000.0;

    fn ticket(server: &str, account: &str, seconds: u64) -> Ticket {
        Ticket::new(server, account, NOW as u64 + seconds).unwrap()
    }

    #[test]
    fn says_why_a_ticket_does_not_count() {
        let key = TicketKey::generate().unwrap();
        let checker = TicketChecker::new("here", &key.public()).unwrap();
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
        let checker = TicketChecker::new("here", &key.public()).unwrap();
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

    /// Whoever else makes tickets has to make the same.
    #[test]
    fn the_format_stays_the_same() {
        let key = TicketKey::from_secret("AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE").unwrap();
        let ticket = Ticket {
            id: [2; ID_BYTES],
            server: "here".into(),
            account: "bob".into(),
            expires: 1_700_000_060,
        };
        let signed = key.sign(&ticket).unwrap();
        let bytes = Base64UrlUnpadded::decode_vec(&signed).unwrap();
        let start = b"\x01\0\0\0\0\x65\x53\xf1\x3c\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x02\x04here\x03bob";
        assert_eq!(bytes[..bytes.len() - 64], start[..]);
        let checker = TicketChecker::new("here", &key.public()).unwrap();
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
            assert!(TicketChecker::new("here", wrong).is_err());
        }
        // The key of a point that anyone can sign for
        let weak = Base64UrlUnpadded::encode_string(&[0; 32]);
        assert!(TicketChecker::new("here", &weak).is_err());
        assert!(TicketChecker::new("", &key.public()).is_err());
    }

    #[test]
    fn names_have_to_fit() {
        assert!(Ticket::new("", "bob", 1).is_err());
        assert!(Ticket::new("here", "", 1).is_err());
        assert!(Ticket::new("here", &"a".repeat(256), 1).is_err());
        assert!(Ticket::new("here", &"a".repeat(255), 1).is_ok());
    }
}
