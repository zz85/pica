//! A company's own page for signing in, over Pica's window.
//!
//! The page asks for the password, and the system's web view shows it in a process of its
//! own. Pica adds nothing to the page and doesn't look into it. What it knows is the
//! address, which is always on screen, and the cookies that a sign-in ends with.
//! Everything else is forgotten when the page closes, and cookies are never on the disk.
//!
//! The view says what it is: WebKit on macOS, and Edge on Windows. Google doesn't want
//! anything to sign in under the name of another browser, and may turn away this one. Then
//! the user's own browser is the way.

// Linux has no page of its own yet, so nothing there asks for most of this.
#![cfg_attr(target_os = "linux", allow(dead_code))]

use crate::system::SAFE;
use url::Url;

#[cfg_attr(target_os = "macos", path = "webpage/mac.rs")]
#[cfg_attr(target_os = "linux", path = "webpage/linux.rs")]
#[cfg_attr(windows, path = "webpage/windows.rs")]
mod own;

#[cfg(feature = "shot")]
pub use own::look;
pub use own::{Page, over};

const WIDTH: f64 = 460.0;
const HEIGHT: f64 = 720.0;
/// The address above the page, and what's said below it.
const TOP: f64 = 36.0;
const BOTTOM: f64 = 104.0;

/// One whose page it can be.
#[derive(Debug)]
pub struct Site {
    pub company: &'static str,
    /// What's said below the page, and where the sign-in is kept.
    about: &'static str,
    /// Whether all of the page may come from this host.
    is_home: fn(&str) -> bool,
    /// Who parts of it may come from, such as the question whether it's a person.
    parts: &'static [&'static str],
    /// What the address says about how it's going. Nothing else is known.
    trouble: fn(&str) -> Option<&'static str>,
    /// Ends the sign-in.
    cookie: &'static str,
    /// Who else gets cookies that are necessary, if one isn't enough.
    others: Option<&'static str>,
}

pub static GOOGLE: Site = Site {
    company: "Google",
    about: "Only Google sees your password. Pica gets a sign-in that could open your whole \
         Google account. It uses that for photos only, and keeps it in",
    is_home: is_google,
    parts: &["google.com", "youtube.com"],
    trouble: trouble_at_google,
    cookie: "oauth_token",
    others: None,
};

pub static APPLE: Site = Site {
    company: "Apple",
    about: "Only Apple sees your password. Choose “Keep me signed in”. Pica gets a sign-in that \
         could open all of your iCloud. It uses that for photos only, and keeps it in",
    is_home: |host| matches!(host, "www.icloud.com" | "idmsa.apple.com"),
    parts: &["apple.com", "icloud.com", "cdn-apple.com"],
    trouble: |_| None,
    cookie: "X-APPLE-WEBAUTH-TOKEN",
    others: Some("setup.icloud.com"),
};

const REFUSED: &str = "Google doesn't let this account sign in here. Your browser can do it.";
const NO_PASSKEYS: &str = if cfg!(target_os = "macos") {
    "Passkeys and security keys don't work in here. Choose “Try another way”, or use your browser."
} else {
    "If your passkey doesn't work in here, choose “Try another way”, or use your browser."
};

/// What came of it.
pub enum Outcome {
    /// The value of the cookie, or all of them.
    SignedIn(String),
    Cancelled,
    /// The user would rather do it in a browser.
    ByHand,
}

/// Where a link or a page leads.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Here,
    /// To the user's browser.
    Out,
    Nowhere,
}

/// Google's sign-in also passes by its addresses in other countries and YouTube's.
fn is_google(host: &str) -> bool {
    let is_country = |end: &str| {
        let end = end
            .strip_prefix("co.")
            .or(end.strip_prefix("com."))
            .unwrap_or(end);
        end == "com" || end.len() == 2 && end.bytes().all(|b| b.is_ascii_lowercase())
    };
    let google = host.strip_prefix("accounts.google.");
    host == "accounts.youtube.com" || google.is_some_and(is_country)
}

fn trouble_at_google(path: &str) -> Option<&'static str> {
    if path.ends_with("/rejected") {
        return Some(REFUSED);
    }
    let asks = |how: &str| path.contains(&format!("/challenge/{how}"));
    (asks("pk") || asks("sk")).then_some(NO_PASSKEYS)
}

/// Tests have pages of their own on this computer.
fn is_test(scheme: &str, host: &str) -> bool {
    cfg!(feature = "shot") && (scheme, host) == ("http", "127.0.0.1")
}

impl Site {
    /// Whose page is at this address, if that can be shown here.
    pub fn at(address: &str) -> Option<&'static Self> {
        let Place { scheme, host, path } = Place::of(address)?;
        if is_test(&scheme, &host) {
            return Some(match path.starts_with("/photos") {
                true => &APPLE,
                false => &GOOGLE,
            });
        }
        let mut all = [&GOOGLE, &APPLE].into_iter();
        all.find(|site| scheme == "https" && (site.is_home)(&host))
    }

    /// What to say at an address.
    fn words(&self, path: &str) -> String {
        let trouble = (self.trouble)(path);
        trouble.map_or_else(|| format!("{} {SAFE}.", self.about), str::to_owned)
    }

    /// What to say if an account leads to somebody else's page.
    fn elsewhere(&self) -> String {
        format!(
            "This account signs in on a page that isn't {}'s. Use your browser for it.",
            self.company
        )
    }

    /// `whole` if it's about the whole page rather than a part of it, and `asked` if
    /// the user has clicked a link.
    fn way(&self, scheme: &str, host: &str, whole: bool, asked: bool) -> Way {
        let is_of = |name: &&str| host == *name || host.ends_with(&format!(".{name}"));
        match scheme {
            _ if is_test(scheme, host) => Way::Here,
            "https" if (self.is_home)(host) => Way::Here,
            "about" if !whole => Way::Here,
            "https" if !whole && self.parts.iter().any(is_of) => Way::Here,
            "https" if asked => Way::Out,
            _ => Way::Nowhere,
        }
    }

    /// What a finished sign-in leaves behind for the page at this host: the value of the
    /// one cookie, or all that are necessary.
    fn find(&self, host: &str, cookies: &[Cookie]) -> Option<String> {
        let here = |cookie: &&Cookie| belongs(&cookie.domain, host);
        let is_it = |cookie: &&Cookie| cookie.name == self.cookie && !cookie.value.is_empty();
        let found = cookies.iter().filter(here).find(is_it)?;
        let Some(other) = self.others else {
            return Some(found.value.clone());
        };
        let wanted = cookies.iter();
        let wanted = wanted.filter(|cookie| here(cookie) || belongs(&cookie.domain, other));
        let mut all: Vec<String> = wanted
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect();
        all.sort();
        Some(all.join("; "))
    }
}

struct Cookie {
    name: String,
    value: String,
    domain: String,
}

/// Whether a cookie of a domain belongs to the page at this host.
fn belongs(domain: &str, host: &str) -> bool {
    let domain = domain.trim_start_matches('.');
    host == domain || host.ends_with(&format!(".{domain}")) && domain.contains('.')
}

/// Where an address is.
struct Place {
    scheme: String,
    host: String,
    path: String,
}

impl Place {
    fn of(address: &str) -> Option<Self> {
        let url = Url::parse(address).ok()?;
        Some(Self {
            scheme: url.scheme().to_owned(),
            host: url.host_str().unwrap_or_default().to_ascii_lowercase(),
            path: url.path().to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a page's own address leads.
    fn page(site: &Site, address: &str) -> Way {
        let (scheme, rest) = address.split_once("://").unwrap();
        let host = rest.split('/').next().unwrap();
        site.way(scheme, host, true, false)
    }

    #[test]
    fn only_googles_sign_in_opens_here() {
        for address in [
            "https://accounts.google.com/EmbeddedSetup",
            "https://accounts.google.de/accounts/SetSID",
            "https://accounts.google.co.uk/accounts/SetSID",
            "https://accounts.google.com.sg/accounts/SetSID",
            "https://accounts.youtube.com/accounts/SetSID",
        ] {
            assert_eq!(page(&GOOGLE, address), Way::Here, "{address}");
        }
        for address in [
            "http://accounts.google.com/EmbeddedSetup",
            "https://accounts.google.com.example.org/EmbeddedSetup",
            "https://accounts.google.evil.com/EmbeddedSetup",
            "https://accounts.google./EmbeddedSetup",
            "https://accounts-google.com/EmbeddedSetup",
            "https://myaccount.google.com/",
            "https://www.icloud.com/photos/",
            "https://sso.example.org/saml",
            "file:///etc/passwd",
            "about://blank",
        ] {
            assert_eq!(page(&GOOGLE, address), Way::Nowhere, "{address}");
        }
        // Help opens in the browser, but only after a click.
        let way = |scheme, host, whole, asked| GOOGLE.way(scheme, host, whole, asked);
        assert_eq!(way("https", "support.google.com", true, true), Way::Out);
        assert_eq!(way("mailto", "", true, true), Way::Nowhere);
        // Parts of the page can come from elsewhere at Google.
        assert_eq!(way("https", "www.google.com", false, false), Way::Here);
        assert_eq!(way("about", "", false, false), Way::Here);
        assert_eq!(way("https", "example.org", false, false), Way::Nowhere);

        let company = |address| Site::at(address).map(|site| site.company);
        let google = "https://accounts.google.com/EmbeddedSetup";
        assert_eq!(company(google), Some("Google"));
        for other in [
            "https://accounts.google.com@example.org/EmbeddedSetup",
            "https://example.com/sign-in",
            "",
        ] {
            assert_eq!(company(other), None, "{other}");
        }
    }

    #[test]
    fn only_apples_sign_in_opens_here() {
        let photos = "https://www.icloud.com/photos/";
        assert_eq!(Site::at(photos).unwrap().company, "Apple");
        assert_eq!(page(&APPLE, photos), Way::Here);
        for address in [
            "http://www.icloud.com/photos/",
            "https://www.icloud.com.example.org/",
            "https://accounts.google.com/",
            "https://www.apple.com/",
        ] {
            assert_eq!(page(&APPLE, address), Way::Nowhere, "{address}");
        }
        // The form is a part of it, from elsewhere at Apple.
        let way = |host, asked| APPLE.way("https", host, false, asked);
        assert_eq!(way("idmsa.apple.com", false), Way::Here);
        assert_eq!(way("appleid.cdn-apple.com", false), Way::Here);
        assert_eq!(way("apple.com.example.org", false), Way::Nowhere);
        assert_eq!(
            APPLE.way("https", "support.apple.com", true, true),
            Way::Out
        );
    }

    #[test]
    fn a_cookie_counts_where_it_belongs() {
        let host = "accounts.google.com";
        assert!(belongs(host, host) && belongs(".google.com", host));
        for other in [
            "accounts.youtube.com",
            "gle.com",
            "com",
            "",
            "x.accounts.google.com",
        ] {
            assert!(!belongs(other, host), "{other}");
        }
    }

    #[test]
    fn a_sign_in_ends_with_its_cookies() {
        let cookies = |all: &[(&str, &str, &str)]| -> Vec<Cookie> {
            let cookie = |(name, value, domain): &(&str, &str, &str)| Cookie {
                name: (*name).into(),
                value: (*value).into(),
                domain: (*domain).into(),
            };
            all.iter().map(cookie).collect()
        };
        let google = "accounts.google.com";
        let mut all = vec![("other", "1", ".google.com"), ("oauth_token", "", google)];
        assert_eq!(GOOGLE.find(google, &cookies(&all)), None);
        all.push(("oauth_token", "x", "example.org"));
        assert_eq!(GOOGLE.find(google, &cookies(&all)), None);
        all.push(("oauth_token", "y", google));
        assert_eq!(GOOGLE.find(google, &cookies(&all)).unwrap(), "y");

        let apple = "www.icloud.com";
        let mut all = vec![
            ("b", "2", ".icloud.com"),
            ("a", "1", "setup.icloud.com"),
            ("c", "3", "www.icloud.com"),
            ("theirs", "4", "idmsa.apple.com"),
        ];
        assert_eq!(APPLE.find(apple, &cookies(&all)), None);
        all.push(("X-APPLE-WEBAUTH-TOKEN", "\"v=1:t=x\"", ".icloud.com"));
        assert_eq!(
            APPLE.find(apple, &cookies(&all)).unwrap(),
            "X-APPLE-WEBAUTH-TOKEN=\"v=1:t=x\"; a=1; b=2; c=3"
        );
    }

    #[test]
    fn the_address_tells_what_goes_wrong() {
        let trouble = GOOGLE.trouble;
        assert_eq!(trouble("/v3/signin/rejected"), Some(REFUSED));
        assert_eq!(
            trouble("/v3/signin/challenge/pk/presend"),
            Some(NO_PASSKEYS)
        );
        assert_eq!(trouble("/v3/signin/challenge/pwd"), None);
        assert_eq!(trouble("/v3/signin/identifier"), None);
    }
}
