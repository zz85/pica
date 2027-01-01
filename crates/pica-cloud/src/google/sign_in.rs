//! The sign-in of an Android phone, which is what the service is made for.
//!
//! The user signs in on Google's own page and gives us a cookie that works
//! once. It buys a token that lasts, which is as good as the phone itself: it
//! can do more than photos. It's only kept in the Keychain, and only sent to the
//! two addresses here.

use super::phone;
use crate::{
    Stop,
    http::{self, Body, Headers, retry_delay},
    session::{Attempt, Grant, Secret, SignIn, SignInError, code},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    io::{self, Read},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

#[cfg(target_os = "macos")]
use crate::keychain::{OURS, one_at_a_time};

/// Google's page for adding an account to a phone.
pub const PAGE: &str = "https://accounts.google.com/EmbeddedSetup";
const FIRST: &str = "https://android.clients.google.com/auth";
const LATER: &str = "https://android.googleapis.com/auth";

const PHOTOS: &str = "com.google.android.apps.photos";
/// Who the app is, by its certificate.
const PHOTOS_SIGNATURE: &str = "24bb24c05e47e0aefa68a58a766179d9b613a600";
const PLAY_SIGNATURE: &str = "38918a453d07199354f8b19af05ec6562ced5788";
const PLAY_VERSION: &str = "240913000";
const SCOPE: &str = "oauth2:openid https://www.googleapis.com/auth/mobileapps.native \
     https://www.googleapis.com/auth/photos.native";

/// Where the sign-in is kept.
pub trait Store: Send + Sync {
    fn load(&self) -> io::Result<Option<Secret>>;
    fn save(&self, secret: &Secret) -> io::Result<()>;
    /// Whether there is one, without looking at it.
    fn has(&self) -> bool;
    fn forget(&self) -> io::Result<()>;
}

pub struct PhoneSignIn(pub Arc<dyn Store>);

/// What makes a phone, and whose it is.
struct Phone {
    email: String,
    /// Sixteen digits that Google knows it by.
    number: String,
    token: Secret,
}

impl Phone {
    fn read(secret: &str) -> Option<Self> {
        let mut parts = url::form_urlencoded::parse(secret.as_bytes()).into_owned();
        let mut next = |name| parts.next().filter(|(n, _)| n == name).map(|(_, v)| v);
        let (email, number) = (next("email")?, next("number")?);
        let token = Zeroizing::new(next("token")?);
        Some(Self {
            email,
            number,
            token,
        })
    }

    fn write(&self) -> Secret {
        form(&[
            ("email", &self.email),
            ("number", &self.number),
            ("token", &self.token),
        ])
    }
}

fn form(fields: &[(&str, &str)]) -> Secret {
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    Zeroizing::new(form.extend_pairs(fields).finish())
}

/// Lines like `Auth=abc`.
fn lines(body: &[u8]) -> HashMap<&str, &str> {
    let text = std::str::from_utf8(body).unwrap_or_default();
    let lines = text.lines().filter_map(|line| line.trim().split_once('='));
    lines.collect()
}

/// Whose library the stored sign-in opens.
pub fn owner(store: &dyn Store) -> io::Result<String> {
    let phone = store.load()?.and_then(|secret| Phone::read(&secret));
    let phone = phone.ok_or_else(|| SignInError(MISSING.into()))?;
    Ok(phone.email.to_lowercase())
}

const MISSING: &str = "Sign in to Google Photos";

/// Finishes a sign-in with the cookie, and keeps what it gets for it. Returns
/// whose it is.
pub fn finish(cookie: &str, store: &dyn Store, stop: &Stop) -> Result<String> {
    let cookie = cookie.trim();
    let cookie = cookie.strip_prefix("oauth_token=").unwrap_or(cookie);
    let cookie = cookie.trim_end_matches(';');
    let fits = (16..=8192).contains(&cookie.len()) && cookie.bytes().all(|b| b.is_ascii_graphic());
    ensure!(
        fits,
        "That isn't the value of oauth_token. Copy it from the cookies of accounts.google.com"
    );
    // The same phone again, if there was one, so that Google doesn't list
    // another one each time.
    let before = store.load().ok().flatten();
    let number = match before.and_then(|secret| Phone::read(&secret)) {
        Some(phone) => phone.number,
        None => new_number()?,
    };
    let request = form(&[
        ("accountType", "HOSTED_OR_GOOGLE"),
        // The cookie says who it is, but there has to be something.
        ("Email", "oauth-token@example.com"),
        ("has_permission", "1"),
        ("add_account", "1"),
        ("ACCESS_TOKEN", "1"),
        ("Token", cookie),
        ("service", "ac2dm"),
        ("source", "android"),
        ("androidId", &number),
        ("device_country", "us"),
        ("operatorCountry", "us"),
        ("lang", "en"),
        ("sdk_version", "17"),
        ("google_play_services_version", PLAY_VERSION),
        ("client_sig", PLAY_SIGNATURE),
        ("callerSig", PLAY_SIGNATURE),
        ("droidguard_results", "dummy123"),
    ]);
    let mut headers = Headers::default();
    headers.add("user-agent", phone::SIGNING_IN)?;
    headers.add("accept-encoding", "identity")?;
    // The cookie only works once, so this mustn't be sent again.
    let answer = post(FIRST, headers, &request, stop).context("Can't reach Google's sign-in")?;
    let status = answer.status();
    let body = Zeroizing::new(answer.body().context("Can't reach Google's sign-in")?);
    let answer = lines(&body);
    if let Some(error) = answer.get("Error") {
        match code(error).as_deref() {
            Some("BadAuthentication") => {
                bail!("Google didn't accept the cookie. It works once, so sign in for a new one")
            }
            Some("NeedsBrowser") => bail!("Google wants you to sign in on its page once more"),
            Some(code) => bail!("Google refused the sign-in ({code})"),
            None => bail!("Google refused the sign-in"),
        }
    }
    ensure!(
        status == 200,
        "Google's sign-in answered with HTTP {status}"
    );
    let token = answer.get("Token").filter(|token| !token.is_empty());
    let email = answer.get("Email").filter(|email| email.contains('@'));
    let phone = Phone {
        email: (*email.context("Google didn't say who signed in")?).to_owned(),
        number,
        token: Zeroizing::new((*token.context("Google sent no sign-in")?).to_owned()),
    };
    // It's of no use if it doesn't open the photos.
    let secret = phone.write();
    match request_access(&phone, stop) {
        Attempt::Granted(_) => {}
        Attempt::Refused(code) => {
            let code = code.map_or(String::new(), |code| format!(" ({code})"));
            bail!("Google doesn't let this account's photos be opened this way{code}");
        }
        Attempt::Retry(why, _) | Attempt::Failed(why) => {
            bail!("Can't open the photos of this account: {why}")
        }
    }
    store.save(&secret)?;
    Ok(phone.email.to_lowercase())
}

fn new_number() -> io::Result<String> {
    let mut bytes = [0; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Redirects are not followed, so the secret can't go anywhere else.
fn post<'a>(
    url: &'static str,
    headers: Headers,
    form: &str,
    stop: &'a Stop,
) -> io::Result<http::Incoming<'a>> {
    let post = reqwest::Method::POST;
    http::send(post, url, headers, Body::Form(form), stop)
}

fn request_access(phone: &Phone, stop: &Stop) -> Attempt {
    let request = form(&[
        ("androidId", &phone.number),
        ("app", PHOTOS),
        ("callerPkg", PHOTOS),
        ("callerSig", PHOTOS_SIGNATURE),
        ("client_sig", PHOTOS_SIGNATURE),
        ("device_country", "us"),
        ("operatorCountry", "us"),
        ("Email", &phone.email),
        ("google_play_services_version", PLAY_VERSION),
        ("lang", "en_US"),
        ("oauth2_foreground", "1"),
        ("sdk_version", "33"),
        ("service", SCOPE),
        ("source", "android"),
        ("Token", &phone.token),
    ]);
    let mut headers = Headers::default();
    let added = headers
        .add("user-agent", phone::GETTING_ACCESS)
        .and_then(|()| headers.add("app", PHOTOS))
        .and_then(|()| headers.add_secret("device", &phone.number));
    if let Err(e) = added {
        return Attempt::broke(e);
    }
    let answer = match post(LATER, headers, &request, stop) {
        Ok(answer) => answer,
        Err(e) => return Attempt::broke(e),
    };
    let status = answer.status();
    let wait = retry_delay(answer.header("retry-after"));
    let body = match answer.body() {
        Ok(body) => Zeroizing::new(body),
        Err(e) => return Attempt::broke(e),
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    understand(status, &body, wait, now.unwrap_or_default())
}

/// What an answer means. `now` counts from 1970.
fn understand(status: u16, body: &[u8], wait: Option<Duration>, now: Duration) -> Attempt {
    let answer = lines(body);
    let error = answer.get("Error").copied();
    match (status, error) {
        (_, Some("ServiceUnavailable" | "NetworkError" | "Timeout")) => {
            Attempt::Retry("it's busy".into(), wait)
        }
        (200 | 400 | 401 | 403, Some(error)) => Attempt::Refused(code(error)),
        (200, None) if answer.get("TokenEncrypted") == Some(&"1") => {
            Attempt::Failed("this account only signs in on a real phone".into())
        }
        (200, None) => {
            let until = answer.get("Expiry").and_then(|t| t.parse().ok());
            let life = until.map_or(Duration::from_secs(1800), |t| {
                Duration::from_secs(t).saturating_sub(now)
            });
            // At least a minute, in case this Mac's clock is ahead.
            let life = life.clamp(Duration::from_secs(60), Duration::from_secs(86_400));
            let token = answer.get("Auth").map(|token| (*token).to_owned());
            match token.and_then(|token| Grant::new(token, life)) {
                Some(grant) => Attempt::Granted(grant),
                None => Attempt::Failed("unexpected answer".into()),
            }
        }
        (401 | 403, None) => Attempt::Refused(None),
        (408 | 429 | 500..=599, _) => Attempt::Retry(format!("HTTP {status}"), wait),
        _ => Attempt::Failed(format!("HTTP {status}")),
    }
}

impl SignIn for PhoneSignIn {
    fn read(&self, _refused: bool) -> io::Result<Secret> {
        let secret = self.0.load()?;
        secret.ok_or_else(|| SignInError(MISSING.into()).into())
    }

    fn exchange(&self, secret: &str, stop: &Stop) -> Attempt {
        match Phone::read(secret) {
            Some(phone) => request_access(&phone, stop),
            None => Attempt::Refused(None),
        }
    }

    fn refused(&self, code: Option<&str>) -> String {
        let code = code.map_or(String::new(), |code| format!(" ({code})"));
        format!("Google no longer accepts the sign-in{code}. Connect again to renew it")
    }

    fn unavailable(&self, why: &str) -> String {
        format!("Can't reach Google's sign-in: {why}")
    }
}

/// The one of our sign-ins in the Keychain that's called this.
#[cfg(target_os = "macos")]
pub struct Keychain(pub &'static str);

#[cfg(target_os = "macos")]
impl Store for Keychain {
    fn load(&self) -> io::Result<Option<Secret>> {
        let _reading = one_at_a_time();
        Ok(OURS.read(self.0)?)
    }

    fn save(&self, secret: &Secret) -> io::Result<()> {
        let _reading = one_at_a_time();
        Ok(OURS.save(self.0, secret)?)
    }

    fn has(&self) -> bool {
        OURS.has(self.0)
    }

    fn forget(&self) -> io::Result<()> {
        let _reading = one_at_a_time();
        Ok(OURS.forget(self.0)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_is_kept_as_it_was() {
        let phone = Phone {
            email: "a+b@example.com".into(),
            number: "0123456789abcdef".into(),
            token: Zeroizing::new("aas_et/x=&y".into()),
        };
        let read = Phone::read(&phone.write()).unwrap();
        assert_eq!((&read.email, &read.number), (&phone.email, &phone.number));
        assert_eq!(*read.token, *phone.token);
        assert!(Phone::read("token=x").is_none() && Phone::read("").is_none());
        let numbers = [new_number().unwrap(), new_number().unwrap()];
        assert!(numbers[0] != numbers[1] && numbers[0].len() == 16);
    }

    #[test]
    fn answers_are_told_apart() {
        let now = Duration::from_secs(1000);
        let ask = |status, body: &str| match understand(status, body.as_bytes(), None, now) {
            Attempt::Granted(grant) => format!("granted {}", grant.life.as_secs()),
            Attempt::Refused(code) => format!("refused {}", code.unwrap_or_default()),
            Attempt::Retry(..) => "retry".into(),
            Attempt::Failed(why) => why,
        };
        assert_eq!(
            ask(200, "SID=x\nAuth=ya29.a\nExpiry=4600\n"),
            "granted 3600"
        );
        assert_eq!(ask(200, "Auth=ya29.a"), "granted 1800");
        assert_eq!(ask(200, "Auth=ya29.a\nExpiry=5"), "granted 60");
        assert_eq!(
            ask(403, "Error=BadAuthentication"),
            "refused BadAuthentication"
        );
        // An error never repeats a secret.
        assert_eq!(ask(403, "Error=aas_et/secret"), "refused ");
        assert_eq!(ask(403, "Error=ServiceUnavailable"), "retry");
        assert_eq!(ask(503, ""), "retry");
        assert_eq!(ask(200, "Url=x"), "unexpected answer");
        assert!(ask(200, "TokenEncrypted=1\nAuth=x").contains("real phone"));
    }
}
