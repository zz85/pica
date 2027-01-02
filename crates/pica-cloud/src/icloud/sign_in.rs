//! The sign-in of a browser, which is what Apple's page makes.
//!
//! The user signs in on Apple's own page, so nobody here ever sees a password. What
//! Pica gets are the cookies that the page has afterwards. They're only kept in the
//! Keychain, and only sent to iCloud's own addresses.
//!
//! Whoever has turned on Advanced Data Protection also has to allow it on one of their
//! devices, and that's over after an hour or so.

use crate::{
    Stop,
    http::{self, Body, Headers, Incoming, retry_delay},
    session::{Attempt, Grant, Secret, SignIn, SignInError, is_refusal},
    store::Store,
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use url::{Url, form_urlencoded};
use zeroize::Zeroizing;

pub const PAGE: &str = "https://www.icloud.com/photos/";
pub const HOME: &str = "https://www.icloud.com";
const SETUP: &str = "https://setup.icloud.com/setup/ws/1";
/// The page opens in the browser that comes with the system, which says this, or something
/// newer. Whatever its cookies are sent with says the same.
pub const BROWSER: &str = if cfg!(windows) {
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
     Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0"
} else {
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)"
};
/// The page's own version, which every request has.
const BUILD: [(&str, &str); 2] = [
    ("clientBuildNumber", "2534Project66"),
    ("clientMasteringNumber", "2534B22"),
];
/// There's no other way to tell that somebody is signed in.
const SIGNED_IN: &str = "X-APPLE-WEBAUTH-TOKEN";
/// Opens photos that are encrypted from end to end.
const UNLOCKED: &str = "X-APPLE-WEBAUTH-PCS-Photos";
/// After this, the cookies are renewed, although they're good for longer.
const LIFE: Duration = Duration::from_secs(6 * 3600);
/// How often to ask whether the user has allowed it on their device, and how many times.
const AGAIN: Duration = Duration::from_secs(3);
const LONGEST: u32 = 40;

const MISSING: &str = "Sign in to iCloud Photos";
pub const LOCKED: &str = "iCloud Photos is locked by Advanced Data Protection. Connect again, \
     and allow it on your iPhone or Mac";

/// Cookies, by their names. All of them go to all of iCloud.
#[derive(Default, PartialEq)]
struct Jar(BTreeMap<String, String>);

impl Jar {
    /// What a browser sends: `a=b; c=d`.
    fn read(text: &str) -> Self {
        let text = text.trim();
        let text = match text.get(..7) {
            Some(start) if start.eq_ignore_ascii_case("cookie:") => &text[7..],
            _ => text,
        };
        let mut jar = Self::default();
        for cookie in text.split(';') {
            if let Some((name, value)) = cookie.trim().split_once('=') {
                jar.put(name, value);
            }
        }
        jar
    }

    fn put(&mut self, name: &str, value: &str) {
        let fits = |text: &str| text.bytes().all(|b| b.is_ascii_graphic() && b != b';');
        if !name.is_empty() && fits(name) && fits(value) {
            self.0.insert(name.to_owned(), value.to_owned());
        }
    }

    fn write(&self) -> String {
        let cookies = self.0.iter().map(|(name, value)| format!("{name}={value}"));
        cookies.collect::<Vec<_>>().join("; ")
    }

    /// Takes in what an answer changes.
    fn take(&mut self, answer: &Incoming) {
        for line in answer.all("set-cookie") {
            self.set(line);
        }
    }

    fn set(&mut self, line: &str) {
        let mut parts = line.split(';').map(str::trim);
        let Some((name, value)) = parts.next().and_then(|cookie| cookie.split_once('=')) else {
            return;
        };
        let is_over = parts.any(|part| {
            let (what, when) = part.split_once('=').unwrap_or((part, ""));
            match &*what.to_ascii_lowercase() {
                "max-age" => when.parse().is_ok_and(|seconds: i64| seconds <= 0),
                // Long ago is how a server takes a cookie back.
                "expires" => when.contains("1970"),
                _ => false,
            }
        });
        match is_over || value.is_empty() {
            true => drop(self.0.remove(name)),
            false => self.put(name, value),
        }
    }

    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
}

/// Everything that's kept of a sign-in.
struct Pass {
    /// What the page calls this browser.
    client: String,
    cookies: Jar,
}

impl Pass {
    fn read(secret: &str) -> Option<Self> {
        let mut parts = form_urlencoded::parse(secret.as_bytes()).into_owned();
        let mut next = |name| parts.next().filter(|(n, _)| n == name).map(|(_, v)| v);
        Some(Self {
            client: next("client")?,
            cookies: Jar::read(&Zeroizing::new(next("cookies")?)),
        })
    }

    fn write(&self) -> Secret {
        let mut form = form_urlencoded::Serializer::new(String::new());
        form.append_pair("client", &self.client);
        form.append_pair("cookies", &Zeroizing::new(self.cookies.write()));
        Zeroizing::new(form.finish())
    }

    fn load(store: &dyn Store) -> io::Result<Self> {
        let pass = store.load()?.and_then(|secret| Self::read(&secret));
        pass.ok_or_else(|| SignInError(MISSING.into()).into())
    }

    /// Asks the part of iCloud that looks after sign-ins.
    fn ask<'a>(
        &mut self,
        method: Method,
        what: &str,
        body: &str,
        stop: &'a Stop,
    ) -> io::Result<Incoming<'a>> {
        let mut url = Url::parse(&format!("{SETUP}/{what}")).map_err(io::Error::other)?;
        url.query_pairs_mut().extend_pairs(common(&self.client));
        let body = match method == Method::GET {
            true => Body::Empty,
            false => Body::Text(body),
        };
        let headers = headers(&self.cookies.write())?;
        let answer = http::send(method, url.as_str(), headers, body, stop)?;
        self.cookies.take(&answer);
        Ok(answer)
    }
}

/// What every request says about who asks.
pub fn common(client: &str) -> impl Iterator<Item = (&str, &str)> {
    BUILD.into_iter().chain([("clientId", client)])
}

/// The cookies never go along without these, nor anywhere but to iCloud.
pub fn headers(cookies: &str) -> io::Result<Headers> {
    let mut headers = Headers::default();
    headers.add("user-agent", BROWSER)?;
    headers.add("origin", HOME)?;
    headers.add("referer", "https://www.icloud.com/")?;
    headers.add("accept", "application/json")?;
    headers.add_secret("cookie", cookies)?;
    Ok(headers)
}

/// Whose library it is, and where iCloud keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub owner: String,
    /// What the page calls this browser.
    pub client: String,
    /// What iCloud calls the user.
    pub number: String,
    pub database: String,
    pub uploads: Option<String>,
    /// Advanced Data Protection is on, so a sign-in isn't enough.
    pub is_protected: bool,
}

impl Account {
    fn new(answer: &Value, client: &str) -> Result<Self> {
        let user = &answer["dsInfo"];
        let waits = answer["hsaChallengeRequired"] == true && answer["hsaTrustedBrowser"] != true;
        ensure!(
            !waits,
            "Apple still wants the code that it sent to your devices. Sign in once more"
        );
        let services = &answer["webservices"];
        let database = &services["ckdatabasews"];
        let address = |service: &Value| ours(service["url"].as_str()?, "icloud.com");
        let text = |name| user[name].as_str().filter(|text| !text.is_empty());
        let number = match &user["dsid"] {
            Value::String(number) => number.clone(),
            Value::Number(number) => number.to_string(),
            _ => String::new(),
        };
        let owner = text("appleId").or_else(|| text("primaryEmail"));
        let owner = owner.unwrap_or(&number).to_lowercase();
        ensure!(!owner.is_empty(), "Apple didn't say who signed in");
        Ok(Self {
            owner,
            client: client.to_owned(),
            number,
            database: address(database).context("This Apple Account has no iCloud Photos")?,
            uploads: address(&services["photosupload"]),
            is_protected: database["pcsRequired"] == true,
        })
    }
}

/// Where a service is, if that's at somebody we trust with what we send there.
pub fn ours(address: &str, domain: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    let inside = url.host_str()?.strip_suffix(domain)?.ends_with('.');
    let plain = url.username().is_empty() && url.password().is_none();
    (url.scheme() == "https" && inside && plain).then(|| url.origin().ascii_serialization())
}

pub struct WebSignIn {
    pub store: Arc<dyn Store>,
    /// Known once there are access tokens, which are all cookies in one line.
    pub account: Arc<Mutex<Option<Account>>>,
}

impl SignIn for WebSignIn {
    fn read(&self, _refused: bool) -> io::Result<Secret> {
        Ok(Pass::load(&*self.store)?.write())
    }

    fn exchange(&self, secret: &str, stop: &Stop) -> Attempt {
        let Some(mut pass) = Pass::read(secret) else {
            return Attempt::Refused(None);
        };
        let answer = match pass.ask(Method::POST, "validate", "null", stop) {
            Ok(answer) => answer,
            Err(error) => return Attempt::broke(error),
        };
        let status = answer.status();
        let wait = retry_delay(answer.header("retry-after"));
        let body = match answer.body() {
            Ok(body) => Zeroizing::new(body),
            Err(error) => return Attempt::broke(error),
        };
        match status {
            200 => {}
            403 => return Attempt::Refused(None),
            _ if is_refusal(status) => return Attempt::Refused(None),
            408 | 429 | 500..=599 => return Attempt::Retry(format!("HTTP {status}"), wait),
            _ => return Attempt::Failed(format!("HTTP {status}")),
        }
        let answer = serde_json::from_slice(&body).unwrap_or_default();
        let account = match Account::new(&answer, &pass.client) {
            Ok(account) => account,
            Err(error) => return Attempt::Failed(error.to_string()),
        };
        let Some(mut grant) = Grant::new(pass.cookies.write(), LIFE) else {
            return Attempt::Failed("unexpected answer".into());
        };
        let next = pass.write();
        if *next != *secret {
            // These last longer. But the ones from before still work, so it's no reason
            // to stop if they can't be saved.
            let _ = self.store.save(&next);
            grant.next = Some(next);
        }
        *self.account.lock().unwrap() = Some(account);
        Attempt::Granted(grant)
    }

    fn refused(&self, _code: Option<&str>) -> String {
        "Apple no longer accepts the sign-in. Connect again to renew it".into()
    }

    fn unavailable(&self, why: &str) -> String {
        format!("Can't reach iCloud's sign-in: {why}")
    }
}

/// Finishes a sign-in with the page's cookies, and keeps them. Returns whose it is.
pub fn finish(cookies: &str, store: &Arc<dyn Store>, stop: &Stop) -> Result<String> {
    let cookies = Jar::read(cookies);
    ensure!(
        cookies.has(SIGNED_IN),
        "Those aren't the cookies of icloud.com. Copy the whole line, after signing in there"
    );
    let client = uuid()?;
    let secret = Pass { client, cookies }.write();
    // Not kept before it's clear that it works.
    let page = WebSignIn {
        store: Arc::new(crate::store::Memory::default()),
        account: Arc::default(),
    };
    let grant = match page.exchange(&secret, stop) {
        Attempt::Granted(grant) => grant,
        Attempt::Refused(_) => bail!("Apple didn't accept the sign-in. Try once more"),
        Attempt::Retry(why, _) | Attempt::Failed(why) => {
            bail!("Can't open iCloud Photos: {why}")
        }
    };
    store.save(grant.next.as_ref().unwrap_or(&secret))?;
    let account = page.account.lock().unwrap().take();
    Ok(account.context("nobody has signed in")?.owner)
}

/// Whether these cookies also open what's encrypted from end to end.
pub fn is_unlocked(cookies: &str) -> bool {
    Jar::read(cookies).has(UNLOCKED)
}

/// Asks the user's devices whether iCloud's photos may be seen here, as the page does.
/// `tell` gets what the user has to do for that.
pub fn unlock(store: &dyn Store, stop: &Stop, tell: &dyn Fn(&str)) -> Result<()> {
    let mut pass = Pass::load(store)?;
    let workflow = uuid()?.to_uppercase();
    let mut ask = |method: Method, what: &str, mut body: Value| -> Result<Value> {
        body["workflowUuid"] = json!(workflow);
        let answer = pass.ask(method, what, &body.to_string(), stop)?;
        let status = answer.status();
        ensure!(status == 200, "iCloud can't be unlocked (HTTP {status})");
        Ok(serde_json::from_slice(&answer.body()?).unwrap_or_default())
    };
    let post = || Method::POST;
    let state = ask(post(), "requestWebAccessState", json!({}))?;
    ensure!(
        state["isWebAccessAllowed"] != false,
        "Your Apple Account doesn't let anyone see iCloud data on the web. On your iPhone, turn \
         on Settings › your name › iCloud › Access iCloud Data on the Web"
    );
    let mut is_allowed = state["isDeviceConsentedForPCS"] == true;
    if !is_allowed {
        ask(post(), "enableDeviceConsentForPCS", json!({}))?;
        tell("Your iPhone, iPad or Mac asks whether to allow access to iCloud. Allow it there");
        for _ in 0..LONGEST {
            ensure!(stop.sleep(AGAIN), http::stopped());
            let state = ask(post(), "requestWebAccessState", json!({}))?;
            is_allowed = state["isDeviceConsentedForPCS"] == true;
            if is_allowed {
                break;
            }
        }
        ensure!(
            is_allowed,
            "Nobody allowed it on your devices. Connect again to ask once more"
        );
    }
    ask(Method::GET, "generateSessionIdToken", json!({}))?;
    for attempt in 0..LONGEST {
        let wanted = json!({"appName": "photos", "isFinalAttempt": false,
            "derivedFromUserAction": attempt == 0});
        if ask(post(), "requestPCS", wanted)?["status"] == "success" {
            ensure!(
                pass.cookies.has(UNLOCKED),
                "iCloud didn't give the key to the photos"
            );
            store.save(&pass.write())?;
            return Ok(());
        }
        ensure!(stop.sleep(AGAIN), http::stopped());
    }
    bail!("Your devices didn't send the key to the photos. Connect again to ask once more")
}

/// A random number, as Apple writes those.
pub fn uuid() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let text: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let parts = [
        &text[..8],
        &text[8..12],
        &text[12..16],
        &text[16..20],
        &text[20..],
    ];
    Ok(parts.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_are_kept_as_they_were() {
        let mut jar = Jar::read("Cookie: a=\"v=1:t=x==\"; b=2;c=; =x; bad; d=1 2");
        assert_eq!(jar.write(), "a=\"v=1:t=x==\"; b=2; c=");
        jar.set("b=3; Path=/; Domain=.icloud.com; Secure; HttpOnly");
        jar.set("e=5; Expires=Fri, 01-Jan-2038 00:00:00 GMT");
        jar.set("a=x; Max-Age=0");
        jar.set("c=\"\"; Expires=Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(jar.write(), "b=3; e=5");
        let pass = Pass {
            client: "me".into(),
            cookies: jar,
        };
        let read = Pass::read(&pass.write()).unwrap();
        assert_eq!(read.client, "me");
        assert!(read.cookies == pass.cookies);
        assert!(Pass::read("").is_none() && Pass::read("cookies=a").is_none());
    }

    #[test]
    fn cookies_only_go_to_apple() {
        let ours = |address| ours(address, "icloud.com");
        let fine = "https://p42-ckdatabasews.icloud.com:443/x?y";
        assert_eq!(ours(fine).unwrap(), "https://p42-ckdatabasews.icloud.com");
        for other in [
            "http://p42-ckdatabasews.icloud.com",
            "https://p42.icloud.com.example.com",
            "https://noticloud.com",
            "https://icloud.com@example.com",
            "https://example.com/.icloud.com",
            "https://me@p42.icloud.com",
            "",
        ] {
            assert_eq!(ours(other), None, "{other}");
        }
    }

    #[test]
    fn an_account_says_where_its_photos_are() {
        let mut answer = json!({
            "dsInfo": {"appleId": "Me@Example.com", "dsid": "17"},
            "webservices": {
                "ckdatabasews": {"url": "https://p1-ck.icloud.com:443", "pcsRequired": true},
                "photosupload": {"url": "https://elsewhere.example.com"}
            }
        });
        let account = Account::new(&answer, "me").unwrap();
        assert_eq!(
            (&*account.owner, &*account.number),
            ("me@example.com", "17")
        );
        assert!(account.is_protected && account.uploads.is_none());
        answer["hsaChallengeRequired"] = json!(true);
        assert!(Account::new(&answer, "me").is_err());
        answer["hsaTrustedBrowser"] = json!(true);
        answer["webservices"] = json!({});
        assert!(Account::new(&answer, "me").is_err());
    }

    #[test]
    fn names_are_random() {
        let names = [uuid().unwrap(), uuid().unwrap()];
        assert!(names[0] != names[1] && names[0].len() == 36);
        assert_eq!(names[0].as_bytes()[14], b'4');
    }
}
