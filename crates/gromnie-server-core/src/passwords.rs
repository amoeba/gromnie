//! How passwords are stored and checked: as Argon2id hashes, which are slow to
//! make so that nobody can try many guesses if they get the database.
//!
//! That takes about 20 ms and 19 MiB each, so the host decides where it runs,
//! and there's a limit on how many run at once.

use std::sync::{Arc, Mutex};

use argon2::password_hash::{Error as HashError, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use tokio::sync::{Semaphore, oneshot};

use crate::store::StoreError;
use crate::throttle::Throttle;

/// The minimum that OWASP recommends for Argon2id. Hashes say what they were
/// made with, so changing this doesn't affect those that exist.
const MEMORY_KIB: u32 = 19_456;
const ITERATIONS: u32 = 2;
const LANES: u32 = 1;

/// How many can wait for their turn. Clients repeat their login every 2 seconds,
/// so it's fine to ignore some, and nobody has to wait for long.
const MAX_WAITING: usize = 64;

type Job = Box<dyn FnOnce() + Send>;

/// Hashes and checks passwords, for all connections.
pub struct Passwords {
    run: Box<dyn Fn(Job) + Send + Sync>,
    running: Arc<Semaphore>,
    /// Running or waiting
    admitted: Arc<Semaphore>,
    /// Whether another one may start now.
    is_due: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Passwords {
    /// `run` gets jobs that keep a thread busy, and `limit` is how many of them
    /// may run at once. It can return before the job is done.
    pub fn new(
        limit: usize,
        run: impl Fn(Box<dyn FnOnce() + Send>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            run: Box::new(run),
            running: Arc::new(Semaphore::new(limit)),
            admitted: Arc::new(Semaphore::new(limit + MAX_WAITING)),
            is_due: Box::new(|| true),
        }
    }

    /// For hosts that only have one thread. Everything else has to wait.
    pub fn inline() -> Self {
        Self::new(1, |job| job())
    }

    /// Only do `burst` at once and then one per `interval` seconds, so that a
    /// flood of logins leaves time for everything else. The others fail, and
    /// clients try again. `now` returns the time in seconds.
    pub fn with_pace(
        mut self,
        burst: u32,
        interval: f64,
        now: impl Fn() -> f64 + Send + Sync + 'static,
    ) -> Self {
        let throttle = Mutex::new(Throttle::new(burst, interval));
        self.is_due = Box::new(move || {
            let throttle = throttle.lock();
            throttle.is_ok_and(|mut throttle| throttle.allow(now(), ""))
        });
        self
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let admitted = self.admitted.clone().try_acquire_owned().ok();
        let admitted = admitted
            .filter(|_| (self.is_due)())
            .ok_or_else(|| StoreError::new("too many logins at once"))?;
        let running = self.running.clone().acquire_owned().await;
        let running = running.map_err(|err| StoreError::new(err.to_string()))?;
        let (sender, result) = oneshot::channel();
        (self.run)(Box::new(move || {
            // Even if nobody waits for the result anymore, this counts until
            // it's done.
            let _permits = (admitted, running);
            let _ = sender.send(work());
        }));
        let result = result.await;
        result.map_err(|_| StoreError::new("hashing a password was interrupted"))?
    }

    /// Hash a password with a new salt, as a PHC string.
    pub async fn hash(&self, password: &str) -> Result<String, StoreError> {
        let password = password.to_string();
        self.run(move || hash(&password)).await
    }

    /// Hash a password that nobody knows, for an account that doesn't need one.
    pub(crate) async fn hash_unknown(&self) -> Result<String, StoreError> {
        let mut password = [0; 16];
        getrandom::fill(&mut password).map_err(failed)?;
        self.hash(&u128::from_ne_bytes(password).to_string()).await
    }

    /// Whether `hash` is of this password.
    pub(crate) async fn verify(&self, password: &str, hash: String) -> Result<bool, StoreError> {
        let password = password.to_string();
        self.run(move || verify(&password, &hash)).await
    }
}

fn failed(err: impl std::fmt::Display) -> StoreError {
    StoreError::new(format!("hashing a password: {err}"))
}

fn hash(password: &str) -> Result<String, StoreError> {
    let mut salt = [0; 16];
    getrandom::fill(&mut salt).map_err(failed)?;
    let params = Params::new(MEMORY_KIB, ITERATIONS, LANES, None).map_err(failed)?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let hash: PasswordHash = argon2
        .hash_password_with_salt(password.as_bytes(), &salt)
        .map_err(failed)?;
    Ok(hash.to_string())
}

fn damaged(why: impl std::fmt::Display) -> StoreError {
    StoreError::new(format!("the stored password hash is damaged: {why}"))
}

/// A damaged hash is an error, as the password isn't what's wrong then.
fn verify(password: &str, hash: &str) -> Result<bool, StoreError> {
    let hash = PasswordHash::new(hash).map_err(damaged)?;
    // Without these or with a shorter one, argon2 would only say that the
    // password is wrong.
    let length = hash.hash.as_ref().map(|output| output.len());
    if hash.salt.is_none() || length != Some(Params::DEFAULT_OUTPUT_LEN) {
        return Err(damaged("it's incomplete"));
    }
    // argon2 would accept any kind that it knows.
    let version = Some(Version::V0x13.into());
    if hash.algorithm != Algorithm::Argon2id.ident() || hash.version != version {
        return Err(damaged("we don't make this kind"));
    }
    match Argon2::default().verify_password(password.as_bytes(), &hash) {
        Ok(()) => Ok(true),
        Err(HashError::PasswordInvalid) => Ok(false),
        Err(err) => Err(damaged(err)),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::task::{Context, Waker};

    use super::*;

    #[test]
    fn hashes_have_their_own_salt_and_the_right_parameters() {
        let (one, two) = (hash("pw").unwrap(), hash("pw").unwrap());
        assert_ne!(one, two);
        let parsed = PasswordHash::new(&one).unwrap();
        assert_eq!(parsed.salt.unwrap().len(), 16);
        assert!(one.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{one}");
        assert!(verify("pw", &one).unwrap());
        assert!(!verify("PW", &one).unwrap());
        assert!(!verify("", &one).unwrap());
    }

    #[test]
    fn a_hash_that_cannot_be_read_is_an_error() {
        for hash in ["", "pw", "$argon2id$"] {
            assert!(verify("pw", hash).is_err(), "{hash}");
        }
    }

    #[test]
    fn a_hash_of_another_kind_is_an_error() {
        let hash = hash("pw").unwrap();
        for (ours, other) in [
            ("$argon2id$", "$argon2i$"),
            ("$argon2id$", "$argon2d$"),
            ("$v=19$", "$v=16$"),
            ("$v=19$", "$"),
        ] {
            let changed = hash.replacen(ours, other, 1);
            assert_ne!(changed, hash);
            assert!(verify("pw", &changed).is_err(), "{changed}");
        }
    }

    #[tokio::test]
    async fn a_flood_leaves_time_for_everything_else() {
        let clock = Arc::new(Mutex::new(0.0));
        let now = clock.clone();
        let passwords = Passwords::inline().with_pace(3, 0.5, move || *now.lock().unwrap());
        let flood = async || {
            let mut done = 0;
            for _ in 0..100 {
                done += usize::from(passwords.run(|| Ok(())).await.is_ok());
            }
            done
        };
        assert_eq!(flood().await, 3);
        *clock.lock().unwrap() = 1.0;
        assert_eq!(flood().await, 2);
    }

    #[test]
    fn a_flood_cannot_run_or_wait_without_limit() {
        let jobs = Arc::new(Mutex::new(Vec::<Job>::new()));
        let started = jobs.clone();
        let passwords = Passwords::new(2, move |job| started.lock().unwrap().push(job));
        let work = || passwords.run(|| Ok(()));

        let mut context = Context::from_waker(Waker::noop());
        let mut logins: Vec<_> = (0..2 + MAX_WAITING).map(|_| Box::pin(work())).collect();
        for login in &mut logins {
            assert!(login.as_mut().poll(&mut context).is_pending());
        }
        assert_eq!(jobs.lock().unwrap().len(), 2);
        let refused = std::pin::pin!(work()).poll(&mut context);
        assert!(matches!(refused, std::task::Poll::Ready(Err(_))));

        // Whoever gave up still counts until the job is done.
        drop(logins.remove(0));
        assert!(logins[1].as_mut().poll(&mut context).is_pending());
        assert_eq!(jobs.lock().unwrap().len(), 2);
        let job = jobs.lock().unwrap().remove(0);
        job();
        assert!(logins[1].as_mut().poll(&mut context).is_pending());
        assert_eq!(jobs.lock().unwrap().len(), 2);
    }
}
