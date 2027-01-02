//! Pica's own items in the user's keyring, with a sign-in in each.
//!
//! Every desktop has a program for that, and they all talk the same way: GNOME Keyring,
//! KDE's wallet, KeePassXC (https://specifications.freedesktop.org/secret-service). What's
//! in there is encrypted with the user's password, and mostly opens as they sign in to the
//! computer. Otherwise, that program asks. There's no other place where a sign-in is kept.

use crate::session::{Secret, SignInError};
use oo7::dbus::{Collection, Error, Item, Service, ServiceError};
use std::{
    fmt, io,
    sync::{Mutex, MutexGuard, PoisonError},
};
use zeroize::Zeroizing;

/// The same name as the app's own file for desktops.
const OWN: &str = "io.github.zz85.pica";

/// Why the keyring didn't do something.
#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    /// The user doesn't want it to be opened.
    Refused,
    /// There's no program for it.
    Missing,
    /// Whatever it's called over there. Nothing of the sign-in is in it.
    Other(String),
}

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        let bus = match error {
            Error::Dismissed | Error::Service(ServiceError::IsLocked(_)) => return Self::Refused,
            Error::ZBus(bus) | Error::Service(ServiceError::ZBus(bus)) => bus,
            other => return Self::Other(other.to_string()),
        };
        // Nobody has that name, or there's nobody to ask for names.
        let is_missing = match &bus {
            zbus::Error::MethodError(name, ..) => name.ends_with(".ServiceUnknown"),
            zbus::Error::FDO(error) => matches!(**error, zbus::fdo::Error::ServiceUnknown(_)),
            zbus::Error::InputOutput(_) | zbus::Error::Address(_) => true,
            _ => false,
        };
        match is_missing {
            true => Self::Missing,
            false => Self::Other(bus.to_string()),
        }
    }
}

impl From<zbus::Error> for Failed {
    fn from(error: zbus::Error) -> Self {
        Error::from(error).into()
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Refused => {
                f.write_str("Pica needs its sign-ins from your keyring. Connect again and open it")
            }
            Self::Missing => f.write_str(
                "There's no keyring for the sign-in. Install GNOME Keyring or KWallet, and \
                 connect again",
            ),
            Self::Other(why) => write!(f, "Your keyring can't be used for the sign-in ({why})"),
        }
    }
}

impl From<Failed> for io::Error {
    fn from(failed: Failed) -> Self {
        SignInError(failed.to_string()).into()
    }
}

/// One at a time, so that the user isn't asked twice at once.
pub fn one_at_a_time() -> MutexGuard<'static, ()> {
    static USING: Mutex<()> = Mutex::new(());
    USING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every sign-in, by its name. All but [`has`](Self::has) need [`one_at_a_time`].
pub struct SignIns(&'static str);

pub static OURS: SignIns = SignIns(OWN);

impl SignIns {
    /// What an item is found by. Programs that list them show the label.
    fn about<'a>(&self, name: &'a str) -> [(&'static str, &'a str); 2] {
        [("xdg:schema", self.0), ("sign-in", name)]
    }

    async fn find(&self, keyring: &Collection, name: &str) -> Result<Vec<Item>, Failed> {
        Ok(keyring.search_items(&self.about(name)).await?)
    }

    pub fn read(&self, name: &str) -> Result<Option<Secret>, Failed> {
        wait(async {
            // The bus is only for this user, and even so it's encrypted on the way.
            let Some(keyring) = open(&Service::new().await?).await? else {
                return Ok(None);
            };
            let Some(item) = self.find(&keyring, name).await?.into_iter().next() else {
                return Ok(None);
            };
            keyring.unlock(None).await?;
            let secret = item.secret().await?;
            let text = std::str::from_utf8(secret.as_bytes());
            let text = text.map_err(|_| Failed::Other("it isn't text".into()))?;
            Ok(Some(Zeroizing::new(text.to_owned())))
        })
    }

    pub fn save(&self, name: &str, secret: &Secret) -> Result<(), Failed> {
        wait(async {
            // The first one there is, if nobody has needed any before.
            let keyring = Service::new().await?.default_collection().await?;
            keyring.unlock(None).await?;
            let label = format!("Pica: {name}");
            let secret = oo7::Secret::text(secret.as_str());
            // It takes the place of the one from before, or that stays as it is.
            keyring
                .create_item(&label, &self.about(name), secret, true, None)
                .await?;
            Ok(())
        })
    }

    pub fn forget(&self, name: &str) -> Result<(), Failed> {
        wait(async {
            let Some(keyring) = open(&Service::plain().await?).await? else {
                return Ok(());
            };
            let items = self.find(&keyring, name).await?;
            if items.is_empty() {
                return Ok(());
            }
            keyring.unlock(None).await?;
            for item in items {
                item.delete(None).await?;
            }
            Ok(())
        })
    }

    /// Whether there is one. That can be told without opening the keyring.
    pub fn has(&self, name: &str) -> bool {
        let found = wait(async {
            let Some(keyring) = open(&Service::plain().await?).await? else {
                return Ok(false);
            };
            Ok(!self.find(&keyring, name).await?.is_empty())
        });
        found.unwrap_or(false)
    }
}

/// The one that new things go to, if there is any.
async fn open(service: &Service) -> Result<Option<Collection>, Failed> {
    Ok(service.with_alias(Service::DEFAULT_COLLECTION).await?)
}

/// The connection has threads of its own, so this one only waits.
fn wait<T>(what: impl Future<Output = Result<T, Failed>>) -> Result<T, Failed> {
    pollster::block_on(what)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Secret {
        Zeroizing::new(text.into())
    }

    #[test]
    fn what_goes_wrong_is_said_in_words() {
        let say = |error: Error| io::Error::from(Failed::from(error));
        let locked = ServiceError::IsLocked(String::new());
        for refused in [Error::Dismissed, locked.into()] {
            let why = say(refused);
            assert!(why.to_string().contains("open it"), "{why}");
            assert!(crate::session::is_sign_in_error(&why));
        }
        let nobody = zbus::fdo::Error::ServiceUnknown("org.freedesktop.secrets".into());
        let why = say(nobody.into()).to_string();
        assert!(why.contains("Install"), "{why}");
        let other = zbus::fdo::Error::Failed("no space left".into());
        let why = say(other.into()).to_string();
        assert!(why.contains("no space left"), "{why}");
    }

    /// With a real one, and items that nothing else uses. Only runs if somebody wants it to,
    /// such as GitHub.
    #[test]
    #[ignore = "writes to the user's keyring"]
    fn the_real_keyring_keeps_sign_ins() {
        let _using = one_at_a_time();
        let ours = SignIns("io.github.zz85.pica.test");
        let names = ["one", "one 2"];
        for name in names {
            ours.forget(name).unwrap();
        }
        let text = |name: &str| ours.read(name).unwrap().map(|secret| (*secret).clone());
        let count = |name: &str| {
            let count = async {
                let keyring = open(&Service::plain().await?).await?;
                Ok(ours.find(&keyring.unwrap(), name).await?.len())
            };
            wait(count).unwrap()
        };
        // As long as iCloud's cookies can be.
        let long = "ü=&2; ".repeat(1500);
        assert!(!ours.has("one") && text("one").is_none());
        ours.save("one", &secret(&long)).unwrap();
        ours.save("one 2", &secret("2")).unwrap();
        assert!(ours.has("one") && ours.has("one 2") && !ours.has("on"));
        assert_eq!(text("one").unwrap(), long);
        assert_eq!(text("one 2").unwrap(), "2");
        // A new one takes the place of the old one.
        ours.save("one", &secret("new")).unwrap();
        assert_eq!((text("one").unwrap().as_str(), count("one")), ("new", 1));
        ours.forget("one").unwrap();
        assert!(!ours.has("one") && text("one").is_none() && ours.has("one 2"));
        ours.forget("one 2").unwrap();
        assert!(!ours.has("one 2"));
    }
}
