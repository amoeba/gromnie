//! Logins that aren't done yet. They're only in memory, so a restart ends them.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use base64ct::{Base64UrlUnpadded, Encoding};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::{Semaphore, SemaphorePermit};

/// How long someone can take to sign in.
pub const SIGN_IN_TIME: Duration = Duration::from_secs(10 * 60);
/// How long someone can take to type the code into their launcher.
pub const CODE_TIME: Duration = Duration::from_secs(5 * 60);
/// Nobody mistakes these for each other. With 8 of them, there are 656 billion codes, too many
/// to try in time.
const CODE_LETTERS: &[u8; 30] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH: usize = 8;
/// So that nobody can fill the memory. Each takes about 10 KB at most.
const MAX_LOGINS: usize = 4_000;
/// How many logins can begin or finish at once. For each, this asks other servers, which can
/// take long and send a lot.
pub const MAX_BUSY: usize = 32;

/// What a launcher wants.
#[derive(Clone, Debug, Deserialize)]
pub struct Request {
    /// The `id` of a server.
    pub server: String,
    /// If it's empty, the account has the player's handle as its name.
    #[serde(default)]
    pub account: String,
    /// Where the launcher listens, on the player's computer.
    pub port: u16,
    /// The SHA-256 of the launcher's secret, as base64url.
    pub challenge: String,
    /// The browser is on another computer, so it can't get back to the launcher. The player
    /// types the code there.
    #[serde(default)]
    pub elsewhere: bool,
}

impl Request {
    /// Fails with why it makes no sense.
    pub fn check(&self) -> Result<(), &'static str> {
        let account = &self.account;
        if account.len() > 255 || account.contains(char::is_control) {
            return Err("The launcher sent an account name that can't be right.");
        }
        let hash = Base64UrlUnpadded::decode_vec(&self.challenge);
        if self.port < 1024 || !hash.is_ok_and(|hash| hash.len() == 32) {
            return Err("Start this from your launcher.");
        }
        Ok(())
    }
}

struct Timed<T> {
    until: Instant,
    value: T,
}

pub struct Logins<F> {
    busy: Semaphore,
    /// By the `state` that comes back.
    started: Mutex<HashMap<String, Timed<(Request, F)>>>,
    /// Who signed in, by code.
    done: Mutex<HashMap<String, Timed<(String, Request)>>>,
}

impl<F> Default for Logins<F> {
    fn default() -> Self {
        Self {
            busy: Semaphore::new(MAX_BUSY),
            started: Mutex::default(),
            done: Mutex::default(),
        }
    }
}

/// Nothing in here can be left half done by a panic.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Such as `K7QM4XWP`.
fn random_code() -> String {
    let mut code = String::new();
    while code.len() < CODE_LENGTH {
        for byte in rand::random::<[u8; 16]>() {
            // The last few bytes would make some letters more likely.
            let letter = usize::from(byte);
            if letter < 240 && code.len() < CODE_LENGTH {
                code.push(CODE_LETTERS[letter % CODE_LETTERS.len()].into());
            }
        }
    }
    code
}

/// Add something, unless there's too much. Returns whether it was added.
fn add<T>(to: &Mutex<HashMap<String, Timed<T>>>, key: &str, value: T, time: Duration) -> bool {
    let mut all = lock(to);
    let now = Instant::now();
    if all.len() >= MAX_LOGINS {
        all.retain(|_, it| it.until > now);
    }
    let fits = all.len() < MAX_LOGINS;
    if fits {
        let until = now + time;
        all.insert(key.into(), Timed { until, value });
    }
    fits
}

/// Everything works once.
fn take<T>(from: &Mutex<HashMap<String, Timed<T>>>, key: &str) -> Option<T> {
    let found = lock(from).remove(key)?;
    (found.until > Instant::now()).then_some(found.value)
}

impl<F> Logins<F> {
    /// A place to begin or finish a login, to keep until that's done. `None` if there are
    /// too many.
    pub fn place(&self) -> Option<SemaphorePermit<'_>> {
        self.busy.try_acquire().ok()
    }

    /// Returns whether there's room.
    pub fn start(&self, state: &str, request: Request, flow: F) -> bool {
        add(&self.started, state, (request, flow), SIGN_IN_TIME)
    }

    pub fn finish(&self, state: &str) -> Option<(Request, F)> {
        take(&self.started, state)
    }

    /// Returns a code for the launcher, such as `K7QM-4XWP`. If there are too many, it won't
    /// work.
    pub fn make_code(&self, did: String, request: Request) -> String {
        let code = random_code();
        add(&self.done, &code, (did, request), CODE_TIME);
        let (start, end) = code.split_at(CODE_LENGTH / 2);
        format!("{start}-{end}")
    }

    /// Returns who signed in, if `secret` is that of the launcher that asked. The code is
    /// used up either way. Players can type it in any case, with or without the dash.
    pub fn trade(&self, code: &str, secret: &str) -> Option<(String, Request)> {
        let code = code.chars().filter(char::is_ascii_alphanumeric);
        let code: String = code.map(|c| c.to_ascii_uppercase()).collect();
        let (did, request) = take(&self.done, &code)?;
        let hash = Base64UrlUnpadded::encode_string(&Sha256::digest(secret));
        (hash == request.challenge).then_some((did, request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            server: "here".into(),
            account: "bob".into(),
            port: 5000,
            challenge: Base64UrlUnpadded::encode_string(&Sha256::digest("secret")),
            elsewhere: false,
        }
    }

    #[test]
    fn a_code_works_once_and_only_with_the_secret() {
        let logins = Logins::<()>::default();
        let code = logins.make_code("did:web:bob".into(), request());
        assert_eq!(logins.trade(&code, "secret").unwrap().0, "did:web:bob");
        assert!(logins.trade(&code, "secret").is_none());
        let code = logins.make_code("did:web:bob".into(), request());
        assert!(logins.trade(&code, "guess").is_none());
        assert!(logins.trade(&code, "secret").is_none(), "one guess");
    }

    #[test]
    fn everything_ends() {
        let all = Mutex::default();
        assert!(add(&all, "a", 1, Duration::ZERO));
        assert_eq!(take(&all, "a"), None);
        for n in 0..MAX_LOGINS {
            assert!(add(&all, &n.to_string(), n, Duration::ZERO));
        }
        assert!(add(&all, "b", 2, SIGN_IN_TIME), "the old ones make room");
        for n in 1..MAX_LOGINS {
            assert!(add(&all, &n.to_string(), n, SIGN_IN_TIME));
        }
        assert!(!add(&all, "c", 3, SIGN_IN_TIME));
        assert_eq!(take(&all, "b"), Some(2));
    }

    #[test]
    fn requests_that_make_no_sense_are_refused() {
        assert_eq!(request().check(), Ok(()));
        let changes: [fn(&mut Request); 4] = [
            |it| it.account = "a".repeat(256),
            |it| it.account = "a\nb".into(),
            |it| it.port = 80,
            |it| it.challenge = "secret".into(),
        ];
        for change in changes {
            let mut wrong = request();
            change(&mut wrong);
            assert!(wrong.check().is_err(), "{wrong:?}");
        }
    }
}
