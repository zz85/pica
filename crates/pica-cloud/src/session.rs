//! Access tokens, made from a sign-in as needed.
//!
//! What a sign-in consists of, and where it may be sent, is up to each service.
//! Access tokens stay in memory. Neither is logged.

use crate::{
    Stop,
    http::{Incoming, backoff},
};
use std::{
    fmt, io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};
use zeroize::Zeroizing;

const ATTEMPTS: u32 = 5;
const MAX_BACKOFF: Duration = Duration::from_secs(60);

pub type Secret = Zeroizing<String>;

/// How to sign in to a service.
pub trait SignIn: Send + Sync {
    /// Reads the secret that lasts. `refused` if the service has just refused
    /// the one from before.
    fn read(&self, refused: bool) -> io::Result<Secret>;

    /// Gets an access token for it.
    fn exchange(&self, secret: &str, stop: &Stop) -> Attempt;

    /// What to tell the user once the service has refused the secret.
    fn refused(&self, code: Option<&str>) -> String;

    /// What to tell them if it didn't answer.
    fn unavailable(&self, why: &str) -> String;
}

/// Affects every request, so callers stop instead of failing one by one. It's a
/// whole sentence for the user.
#[derive(Debug)]
pub struct SignInError(pub String);

impl fmt::Display for SignInError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignInError {}

impl From<SignInError> for io::Error {
    fn from(e: SignInError) -> Self {
        io::Error::new(io::ErrorKind::PermissionDenied, e)
    }
}

pub fn is_sign_in_error(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|e| e.is::<SignInError>())
}

/// An access token, and how long it works.
pub struct Grant {
    token: Secret,
    pub life: Duration,
    /// The sign-in from now on, if the service has changed it.
    pub next: Option<Secret>,
}

impl Grant {
    pub fn new(token: String, life: Duration) -> Option<Self> {
        let token = Zeroizing::new(token);
        let fits = |b: u8| b.is_ascii_graphic() || b == b' ';
        let fits = !token.is_empty() && token.bytes().all(fits);
        fits.then_some(Self {
            token,
            life,
            next: None,
        })
    }
}

/// Whether an answer means that an access token isn't good, or any more.
pub fn is_refusal(status: u16) -> bool {
    matches!(status, 401 | 421)
}

/// What came of asking for an access token.
pub enum Attempt {
    Granted(Grant),
    Refused(Option<String>),
    Retry(String, Option<Duration>),
    Failed(String),
}

impl Attempt {
    /// The connection didn't hold.
    pub fn broke(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::ConnectionAborted => Self::Retry(error.to_string(), None),
            _ => Self::Failed(error.to_string()),
        }
    }
}

/// An error code, if that's what it is. Anything else could repeat a secret.
pub fn code(text: &str) -> Option<String> {
    let short = (1..=40).contains(&text.len());
    let plain = text.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_');
    (short && plain).then(|| text.to_owned())
}

pub struct Session {
    sign_in: Box<dyn SignIn>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Kept in memory, so that macOS doesn't ask every hour.
    secret: Option<Secret>,
    /// Set by the first access token. Until then, nothing depends on whose
    /// account it is.
    begun: bool,
    /// Why the service refused the sign-in. A newer one could belong to another
    /// account, and a listing must not change accounts midway.
    ended: Option<String>,
    current: Option<Held>,
}

struct Held {
    token: Arc<Secret>,
    renew_at: SystemTime,
    expires_at: SystemTime,
}

enum Failure {
    Refused(Option<String>),
    Unavailable(String),
}

impl Session {
    pub fn new(sign_in: impl SignIn + 'static) -> Self {
        Self {
            sign_in: Box::new(sign_in),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts over, perhaps with another account.
    pub fn reset(&self) {
        *self.state() = State::default();
    }

    /// Whether the service has refused the sign-in, so that the user has to do
    /// it again.
    pub fn has_ended(&self) -> bool {
        self.state().ended.is_some()
    }

    /// The service refuses what it has just given us, so only the user can help.
    pub fn end(&self) -> io::Error {
        let why = self.sign_in.refused(None);
        let mut state = self.state();
        state.current = None;
        state.ended = Some(why.clone());
        SignInError(why).into()
    }

    /// Sends a request, and once more with a new token if that was refused.
    pub fn with_token<'a>(
        &self,
        stop: &Stop,
        send: impl Fn(&str) -> io::Result<Incoming<'a>>,
    ) -> io::Result<Incoming<'a>> {
        let token = self.token(stop)?;
        let answer = send(&token)?;
        if !is_refusal(answer.status()) {
            return Ok(answer);
        }
        send(&self.renew(&token, stop)?)
    }

    /// The current token, renewed at 80% of its life. Threads share a renewal.
    fn token(&self, stop: &Stop) -> io::Result<Arc<Secret>> {
        let mut state = self.state();
        // Wall time, because other clocks stop while a Mac sleeps and tokens don't.
        let now = SystemTime::now();
        if let Some(held) = state.current.as_ref().filter(|held| now < held.renew_at) {
            return Ok(held.token.clone());
        }
        match self.exchange(&mut state, stop) {
            Err(e) if state.ended.is_none() => match &mut state.current {
                // An outage needn't stop work that can still proceed.
                Some(held) if SystemTime::now() < held.expires_at => {
                    held.renew_at = SystemTime::now() + MAX_BACKOFF;
                    Ok(held.token.clone())
                }
                _ => Err(e),
            },
            result => result,
        }
    }

    /// Replaces a token that was refused, unless another thread already has.
    fn renew(&self, refused: &Secret, stop: &Stop) -> io::Result<Arc<Secret>> {
        let mut state = self.state();
        if let Some(held) = &state.current
            && **held.token != **refused
        {
            return Ok(held.token.clone());
        }
        state.current = None;
        self.exchange(&mut state, stop)
    }

    fn exchange(&self, state: &mut State, stop: &Stop) -> io::Result<Arc<Secret>> {
        if let Some(why) = &state.ended {
            return Err(SignInError(why.clone()).into());
        }
        let mut secret = match state.secret.take() {
            Some(secret) => secret,
            None => self.sign_in.read(false)?,
        };
        let mut granted = self.try_hard(&secret, stop);
        if !state.begun && matches!(granted, Err(Failure::Refused(_))) {
            let newer = self.sign_in.read(true)?;
            if *newer != *secret {
                secret = newer;
                granted = self.try_hard(&secret, stop);
            }
        }
        let grant = match granted {
            Ok(grant) => grant,
            Err(Failure::Refused(code)) => {
                let why = self.sign_in.refused(code.as_deref());
                state.current = None;
                state.ended = Some(why.clone());
                return Err(SignInError(why).into());
            }
            Err(Failure::Unavailable(why)) => {
                state.secret = Some(secret);
                return Err(SignInError(self.sign_in.unavailable(&why)).into());
            }
        };
        let now = SystemTime::now();
        let access = Arc::new(grant.token);
        state.secret = Some(grant.next.unwrap_or(secret));
        state.begun = true;
        state.current = Some(Held {
            token: access.clone(),
            renew_at: now + grant.life * 4 / 5,
            expires_at: now + grant.life,
        });
        Ok(access)
    }

    fn try_hard(&self, secret: &str, stop: &Stop) -> Result<Grant, Failure> {
        let mut attempt = 0;
        loop {
            match self.sign_in.exchange(secret, stop) {
                Attempt::Granted(grant) => return Ok(grant),
                Attempt::Refused(code) => return Err(Failure::Refused(code)),
                Attempt::Failed(why) => return Err(Failure::Unavailable(why)),
                Attempt::Retry(why, wait) => {
                    attempt += 1;
                    let long = wait.is_some_and(|wait| wait > MAX_BACKOFF);
                    let wait = wait.unwrap_or_else(|| backoff(attempt - 1));
                    if attempt == ATTEMPTS || long || !stop.sleep(wait) {
                        return Err(Failure::Unavailable(why));
                    }
                }
            }
        }
    }
}
