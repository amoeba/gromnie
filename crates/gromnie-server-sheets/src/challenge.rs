//! How a server shows that it's at its address: a site sends a random number there over UDP,
//! and the server signs it.

use atproto_identity::key::{sign, validate};

use crate::{Key, PublicKey};

const QUESTION: &[u8] = b"gromnie-server, is that you? ";
const ANSWER: &[u8] = b"gromnie-server: yes ";
const RANDOM_BYTES: usize = 32;

pub struct Challenge([u8; RANDOM_BYTES]);

impl Challenge {
    /// `random` has to be new each time, so that nobody can use an older answer.
    pub fn new(random: [u8; RANDOM_BYTES]) -> Self {
        Self(random)
    }

    /// The datagram for the server.
    pub fn question(&self) -> Vec<u8> {
        [QUESTION, &self.0].concat()
    }

    fn signed(&self) -> Vec<u8> {
        [ANSWER, &self.0].concat()
    }

    /// Whether the owner of `key` sent this answer.
    pub fn is_answer(&self, answer: &[u8], key: &PublicKey) -> bool {
        let signature = answer.strip_prefix(ANSWER);
        signature.is_some_and(|it| validate(&key.0, it, &self.signed()).is_ok())
    }
}

impl Key {
    /// What to send back if `datagram` is a question.
    pub fn answer(&self, datagram: &[u8]) -> Option<Vec<u8>> {
        let random = datagram.strip_prefix(QUESTION)?.try_into().ok()?;
        let signature = sign(&self.0, &Challenge(random).signed()).ok()?;
        Some([ANSWER, &signature].concat())
    }
}
