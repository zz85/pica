//! Pica's own item in the Keychain, with every sign-in in it.
//!
//! The Keychain opens an item without asking, but only to the build that saved
//! it: after an update, macOS asks once more. That's why there's only one, however
//! many accounts there are. There's no other place where a sign-in is kept.

use crate::session::{Secret, SignInError};
use core_foundation::data::CFData;
use security_framework::{
    base::Error,
    item::{
        ItemAddOptions, ItemAddValue, ItemClass, ItemSearchOptions, ItemUpdateOptions,
        ItemUpdateValue, Reference, SearchResult, update_item,
    },
    os::macos::{keychain::SecKeychain, keychain_item::SecKeychainItem},
    passwords::get_generic_password,
};
use std::{
    collections::BTreeMap,
    io,
    sync::{Mutex, MutexGuard, PoisonError},
};
use url::form_urlencoded;
use zeroize::Zeroizing;

const OWN: &str = "Pica";
/// The item they're all in. Earlier builds had one for each, named like the sign-in.
const ALL: &str = "Sign-ins";
/// Between the names of what's in there.
const AND: &str = ", ";

const ITEM_NOT_FOUND: i32 = -25300;
const USER_CANCELED: i32 = -128;
const AUTH_FAILED: i32 = -25293;
const INTERACTION_NOT_ALLOWED: i32 = -25308;

/// Why the Keychain didn't do something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    Missing,
    /// The user has said no, or macOS would have had to ask.
    Refused,
    /// An item is still there after it was deleted.
    Stuck,
    /// Whatever macOS calls it.
    Other(i32),
}

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        match error.code() {
            ITEM_NOT_FOUND => Self::Missing,
            USER_CANCELED | AUTH_FAILED | INTERACTION_NOT_ALLOWED => Self::Refused,
            code => Self::Other(code),
        }
    }
}

impl From<Failed> for io::Error {
    fn from(failed: Failed) -> Self {
        let why = match failed {
            Failed::Missing => "A sign-in is gone from Keychain. Connect again".into(),
            Failed::Refused => {
                "Pica needs its sign-ins from Keychain. Connect again and choose Allow".into()
            }
            Failed::Stuck => {
                format!("Keychain didn't delete an old sign-in. Delete “{OWN}” in Keychain Access")
            }
            Failed::Other(code) => format!("Keychain can't be used for the sign-in ({code})"),
        };
        SignInError(why).into()
    }
}

/// One at a time, because reading quietly turns off dialogs for the whole program,
/// and because changing one sign-in writes all of them.
pub fn one_at_a_time() -> MutexGuard<'static, ()> {
    static READING: Mutex<()> = Mutex::new(());
    READING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Pica needs from the Keychain.
pub trait Chain {
    /// Reads one of our items. If another build saved it, macOS has to ask the user.
    fn read(&self, name: &str, may_ask: bool) -> Result<Option<Secret>, Failed>;
    /// The part that macOS tells without asking. None if there's no such item.
    fn comment(&self, name: &str) -> Result<Option<String>, Failed>;
    fn add(&self, name: &str, comment: &str, secret: &Secret) -> Result<(), Failed>;
    /// Changes an item. It still belongs to the build that added it.
    fn change(&self, name: &str, comment: &str, secret: &Secret) -> Result<(), Failed>;
    /// Deletes an item, whoever added it. It's fine if there's none.
    fn delete(&self, name: &str) -> Result<(), Failed>;
}

/// Every sign-in, by its name. All but [`has`](Self::has) need [`one_at_a_time`].
pub struct SignIns<C>(C);

pub static OURS: SignIns<Mac> = SignIns(Mac(OWN));

type All = BTreeMap<String, Secret>;

impl<C: Chain> SignIns<C> {
    pub fn read(&self, name: &str) -> Result<Option<Secret>, Failed> {
        let mut all = self.open()?;
        if let Some(secret) = all.get(name) {
            return Ok(Some(secret.clone()));
        }
        let old = self.0.read(name, false);
        let Some(secret) = old.or_else(|_| self.0.read(name, true))? else {
            return Ok(None);
        };
        all.insert(name.to_owned(), secret.clone());
        // Otherwise it stays where it is, and macOS asks for it again.
        if self.write(&all).is_ok() {
            let _ = self.0.delete(name);
        }
        Ok(Some(secret))
    }

    pub fn save(&self, name: &str, secret: &Secret) -> Result<(), Failed> {
        let mut all = self.open()?;
        all.insert(name.to_owned(), secret.clone());
        self.write(&all)?;
        self.0.delete(name)
    }

    pub fn forget(&self, name: &str) -> Result<(), Failed> {
        self.0.delete(name)?;
        if !self.lists(name)? {
            return Ok(());
        }
        let mut all = self.open()?;
        all.remove(name);
        self.write(&all)
    }

    /// Whether there is one. Neither asks nor waits.
    pub fn has(&self, name: &str) -> bool {
        self.lists(name).unwrap_or(false) || self.0.comment(name).is_ok_and(|item| item.is_some())
    }

    fn lists(&self, name: &str) -> Result<bool, Failed> {
        let names = self.0.comment(ALL)?.unwrap_or_default();
        Ok(names.split(AND).any(|one| one == name))
    }

    /// All there are. macOS only asks if another build saved them.
    fn open(&self) -> Result<All, Failed> {
        if let Ok(all) = self.0.read(ALL, false) {
            return Ok(all.map_or_else(All::new, |all| unpack(&all)));
        }
        let Some(all) = self.0.read(ALL, true)? else {
            return Ok(All::new());
        };
        let all = unpack(&all);
        // So that it doesn't ask this build again.
        let _ = self.replace(&all);
        Ok(all)
    }

    fn write(&self, all: &All) -> Result<(), Failed> {
        if all.is_empty() {
            return self.0.delete(ALL);
        }
        let (names, secret) = pack(all);
        let changed = self.0.change(ALL, &names, &secret);
        changed.or_else(|_| self.replace(all))
    }

    /// Changing what another build has saved would leave it closed to this one.
    fn replace(&self, all: &All) -> Result<(), Failed> {
        let (names, secret) = pack(all);
        self.0.delete(ALL)?;
        // They're nowhere else now, so it's worth another try.
        let add = || self.0.add(ALL, &names, &secret);
        add().or_else(|_| add())
    }
}

/// Their names, and all of them in one text.
fn pack(all: &All) -> (String, Secret) {
    let names: Vec<&str> = all.keys().map(String::as_str).collect();
    let mut text = form_urlencoded::Serializer::new(String::new());
    for (name, secret) in all {
        text.append_pair(name, secret);
    }
    (names.join(AND), Zeroizing::new(text.finish()))
}

fn unpack(text: &str) -> All {
    let pairs = form_urlencoded::parse(text.as_bytes()).into_owned();
    pairs
        .map(|(name, secret)| (name, Zeroizing::new(secret)))
        .collect()
}

/// The user's Keychain. All items have the same service, and differ by account.
pub struct Mac(&'static str);

impl Mac {
    fn item(&self, name: &str) -> ItemSearchOptions {
        search(self.0, name)
    }
}

impl Chain for Mac {
    fn read(&self, name: &str, may_ask: bool) -> Result<Option<Secret>, Failed> {
        let _quiet = match may_ask {
            false => Some(SecKeychain::disable_user_interaction()?),
            true => None,
        };
        let bytes = match get_generic_password(self.0, name).map_err(Failed::from) {
            Ok(bytes) => Zeroizing::new(bytes),
            Err(Failed::Missing) => return Ok(None),
            Err(failed) => return Err(failed),
        };
        let text = std::str::from_utf8(&bytes).unwrap_or_default();
        Ok(Some(Zeroizing::new(text.to_owned())))
    }

    fn comment(&self, name: &str) -> Result<Option<String>, Failed> {
        const COMMENT: &str = "icmt";
        let found = match self.item(name).load_attributes(true).search() {
            Err(error) if error.code() == ITEM_NOT_FOUND => return Ok(None),
            found => found?,
        };
        let about = found.first().and_then(SearchResult::simplify_dict);
        Ok(about.map(|mut about| about.remove(COMMENT).unwrap_or_default()))
    }

    fn add(&self, name: &str, comment: &str, secret: &Secret) -> Result<(), Failed> {
        let value = ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: CFData::from_buffer(secret.as_bytes()),
        };
        let mut item = ItemAddOptions::new(value);
        item.set_service(self.0)
            .set_account_name(name)
            .set_label(self.0)
            .set_comment(comment);
        Ok(item.add()?)
    }

    fn change(&self, name: &str, comment: &str, secret: &Secret) -> Result<(), Failed> {
        let mut new = ItemUpdateOptions::new();
        new.set_value(ItemUpdateValue::Data(CFData::from_buffer(
            secret.as_bytes(),
        )))
        .set_comment(comment);
        Ok(update_item(&self.item(name), &new)?)
    }

    fn delete(&self, name: &str) -> Result<(), Failed> {
        let Some(item) = find(self.0, name)? else {
            return Ok(());
        };
        // By name, macOS refuses if an earlier build saved the item.
        item.delete();
        match find(self.0, name)? {
            None => Ok(()),
            // The line above doesn't tell whether it worked.
            Some(_) => Err(Failed::Stuck),
        }
    }
}

fn search(service: &str, name: &str) -> ItemSearchOptions {
    let mut options = ItemSearchOptions::new();
    options
        .class(ItemClass::generic_password())
        .service(service)
        .account(name);
    options
}

/// Finds an item without reading it, which macOS allows without asking.
pub fn find(service: &str, name: &str) -> Result<Option<SecKeychainItem>, Failed> {
    let found = match search(service, name).load_refs(true).search() {
        Err(error) if error.code() == ITEM_NOT_FOUND => return Ok(None),
        found => found?,
    };
    Ok(found.into_iter().find_map(|found| match found {
        SearchResult::Ref(Reference::KeychainItem(item)) => Some(item),
        _ => None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Item {
        build: u32,
        comment: String,
        secret: Secret,
    }

    /// Items open to the build that added them, and to others if the user allows it.
    #[derive(Default)]
    struct Pretend {
        build: Cell<u32>,
        items: RefCell<BTreeMap<String, Item>>,
        refuses: Cell<bool>,
        asked: Cell<u32>,
        /// How many of the next items can't be added.
        broken: Cell<u32>,
    }

    impl Chain for Pretend {
        fn read(&self, name: &str, may_ask: bool) -> Result<Option<Secret>, Failed> {
            let items = self.items.borrow();
            let Some(item) = items.get(name) else {
                return Ok(None);
            };
            if item.build != self.build.get() {
                if !may_ask {
                    return Err(Failed::Refused);
                }
                self.asked.update(|asked| asked + 1);
                if self.refuses.get() {
                    return Err(Failed::Refused);
                }
            }
            Ok(Some(item.secret.clone()))
        }

        fn comment(&self, name: &str) -> Result<Option<String>, Failed> {
            let items = self.items.borrow();
            Ok(items.get(name).map(|item| item.comment.clone()))
        }

        fn add(&self, name: &str, comment: &str, secret: &Secret) -> Result<(), Failed> {
            if self.broken.get() > 0 {
                self.broken.update(|broken| broken - 1);
                return Err(Failed::Other(-1));
            }
            let item = Item {
                build: self.build.get(),
                comment: comment.into(),
                secret: secret.clone(),
            };
            assert!(self.items.borrow_mut().insert(name.into(), item).is_none());
            Ok(())
        }

        fn change(&self, name: &str, comment: &str, secret: &Secret) -> Result<(), Failed> {
            let mut items = self.items.borrow_mut();
            let item = items.get_mut(name).ok_or(Failed::Missing)?;
            (item.comment, item.secret) = (comment.into(), secret.clone());
            Ok(())
        }

        fn delete(&self, name: &str) -> Result<(), Failed> {
            self.items.borrow_mut().remove(name);
            Ok(())
        }
    }

    impl SignIns<Pretend> {
        /// Another build of Pica starts. Returns how often macOS asked during the last.
        fn update(&self) -> u32 {
            self.0.build.update(|build| build + 1);
            self.0.asked.take()
        }

        fn items(&self) -> Vec<String> {
            self.0.items.borrow().keys().cloned().collect()
        }

        fn text(&self, name: &str) -> Option<String> {
            self.read(name).unwrap().map(|secret| (*secret).clone())
        }
    }

    fn secret(text: &str) -> Secret {
        Zeroizing::new(text.into())
    }

    #[test]
    fn macos_asks_once_for_all_of_them() {
        let ours = SignIns(Pretend::default());
        let names = ["Amazon Photos", "Google Photos", "Google Photos 2"];
        assert!(!ours.has(names[0]) && ours.read(names[0]) == Ok(None));
        for name in names {
            // Whatever is in one doesn't get into another.
            ours.save(name, &secret(&format!("a={name}&b, +%")))
                .unwrap();
        }
        assert_eq!(ours.items(), [ALL]);
        assert_eq!(ours.update(), 0);
        assert!(names.iter().all(|name| ours.has(name)) && !ours.has("Google"));
        assert_eq!(ours.0.asked.get(), 0);
        for _ in 0..2 {
            for name in names {
                assert_eq!(ours.text(name).unwrap(), format!("a={name}&b, +%"));
            }
        }
        assert_eq!(ours.update(), 1);

        // One goes, and the others stay.
        ours.forget(names[1]).unwrap();
        assert!(!ours.has(names[1]) && ours.text(names[1]).is_none());
        assert!(ours.has(names[2]) && ours.text(names[2]).is_some());
        ours.forget(names[1]).unwrap();
        assert_eq!(ours.update(), 1);
        ours.save(names[2], &secret("new")).unwrap();
        assert_eq!(ours.text(names[2]).unwrap(), "new");
        ours.forget(names[0]).unwrap();
        ours.forget(names[2]).unwrap();
        assert_eq!((ours.items().len(), ours.update()), (0, 1));
    }

    #[test]
    fn those_of_earlier_builds_move_in() {
        let ours = SignIns(Pretend::default());
        for name in ["Amazon Photos", "Google Photos", "Google Photos 2"] {
            ours.0.add(name, "", &secret(name)).unwrap();
        }
        ours.update();
        assert!(ours.has("Google Photos") && !ours.has("Google Photos 3"));
        assert_eq!(ours.text("Google Photos").unwrap(), "Google Photos");
        assert_eq!(ours.items(), ["Amazon Photos", "Google Photos 2", ALL]);
        assert_eq!(ours.text("Amazon Photos").unwrap(), "Amazon Photos");
        // This one is forgotten before anyone has read it.
        ours.forget("Google Photos 2").unwrap();
        assert!(!ours.has("Google Photos 2"));
        assert_eq!(ours.items(), [ALL]);
        // Once for each of them, for the last time.
        assert_eq!(ours.update(), 2);
        assert_eq!(ours.text("Amazon Photos").unwrap(), "Amazon Photos");
        assert_eq!(ours.text("Google Photos").unwrap(), "Google Photos");
        assert_eq!(ours.update(), 1);
    }

    #[test]
    fn nothing_is_lost_if_it_does_not_work() {
        let ours = SignIns(Pretend::default());
        ours.save("one", &secret("1")).unwrap();
        ours.0.add("two", "", &secret("2")).unwrap();
        ours.update();
        ours.0.refuses.set(true);
        assert_eq!(ours.read("one"), Err(Failed::Refused));
        assert_eq!(ours.save("three", &secret("3")), Err(Failed::Refused));
        assert_eq!(ours.forget("one"), Err(Failed::Refused));
        assert!(ours.has("one") && ours.has("two"));
        assert_eq!(ours.items(), [ALL, "two"]);

        ours.0.refuses.set(false);
        ours.0.broken.set(1);
        assert_eq!(ours.text("one").unwrap(), "1");
        assert_eq!(ours.text("two").unwrap(), "2");
        assert_eq!(ours.items(), [ALL]);
        let why = io::Error::from(Failed::Refused).to_string();
        assert!(why.contains("choose Allow"), "{why}");
    }

    /// With the real Keychain, and an item that nothing else uses. macOS can't ask
    /// anything meanwhile. Only runs if somebody wants it to.
    #[test]
    #[ignore = "writes to the user's Keychain"]
    fn the_real_keychain_works_like_that() {
        let _reading = one_at_a_time();
        let _quiet = SecKeychain::disable_user_interaction().unwrap();
        let ours = SignIns(Mac("Pica test, can be deleted"));
        ours.0.delete(ALL).unwrap();
        ours.0.delete("one").unwrap();
        let run = || -> Result<(), Failed> {
            assert!(!ours.has("one") && ours.read("one")?.is_none());
            ours.0.add("one", "", &secret("1"))?;
            assert!(ours.has("one"));
            assert_eq!(ours.read("one")?.unwrap().as_str(), "1");
            // It has moved.
            assert_eq!(ours.0.comment("one")?, None);
            ours.save("two", &secret("ü=&2"))?;
            assert_eq!(ours.0.comment(ALL)?.as_deref(), Some("one, two"));
            assert!(ours.has("one") && ours.has("two") && !ours.has("t"));
            assert_eq!(ours.read("two")?.unwrap().as_str(), "ü=&2");
            ours.replace(&ours.open()?)?;
            assert_eq!(ours.read("one")?.unwrap().as_str(), "1");
            ours.forget("one")?;
            assert!(!ours.has("one") && ours.has("two"));
            assert_eq!(ours.read("two")?.unwrap().as_str(), "ü=&2");
            ours.forget("two")?;
            assert!(!ours.has("two") && ours.0.comment(ALL)?.is_none());
            Ok(())
        };
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
        ours.0.delete(ALL).unwrap();
        ours.0.delete("one").unwrap();
        done.unwrap().unwrap();
    }
}
