//! Pica's own entries in Windows' Credential Manager, with every sign-in in them.
//!
//! Windows encrypts them for the user who is signed in to it, and never asks anything. An
//! entry holds no more than 2560 bytes, which isn't enough for the cookies of some
//! services. So each sign-in is in several, and one more says which of them belong
//! together. That one changes last: whatever goes wrong before, the sign-in from before is
//! still whole. There's no other place where a sign-in is kept.

use crate::session::{Secret, SignInError};
#[cfg(windows)]
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::{fmt::Write as _, io};
use zeroize::Zeroizing;

const OWN: &str = "Pica";
/// What Windows allows for one.
const MOST: usize = 5 * 512;

/// Why Windows didn't do something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// A part is gone, or isn't what was saved.
    Broken,
    /// Whatever Windows calls it.
    Other(u32),
}

impl From<Failed> for io::Error {
    fn from(failed: Failed) -> Self {
        let why = match failed {
            Failed::Broken => {
                "A sign-in is gone from Windows' Credential Manager. Connect again".into()
            }
            Failed::Other(code) => {
                format!("Windows' Credential Manager can't be used for the sign-in ({code})")
            }
        };
        SignInError(why).into()
    }
}

/// One at a time, because a sign-in is in several entries.
#[cfg(windows)]
pub fn one_at_a_time() -> MutexGuard<'static, ()> {
    static USING: Mutex<()> = Mutex::new(());
    USING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What Pica needs from the Credential Manager.
pub trait Vault {
    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Failed>;
    /// Adds an entry, or replaces it.
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), Failed>;
    /// It's fine if there's none.
    fn delete(&self, name: &str) -> Result<(), Failed>;
    /// The names of all that begin like this.
    fn list(&self, start: &str) -> Result<Vec<String>, Failed>;
}

/// Every sign-in, by its name. All but [`has`](Self::has) need [`one_at_a_time`].
pub struct SignIns<V> {
    vault: V,
    /// What all of their names begin with.
    own: &'static str,
}

#[cfg(windows)]
pub static OURS: SignIns<windows::Windows> = SignIns {
    vault: windows::Windows,
    own: OWN,
};

/// Which entries a sign-in is in.
#[derive(Debug, PartialEq)]
struct Parts {
    /// Different each time it's saved.
    edition: String,
    count: usize,
}

impl Parts {
    fn read(text: &[u8]) -> Option<Self> {
        let (edition, count) = std::str::from_utf8(text).ok()?.split_once(' ')?;
        Some(Self {
            edition: edition.to_owned(),
            count: count.parse().ok()?,
        })
    }
}

impl<V: Vault> SignIns<V> {
    fn entry(&self, name: &str) -> String {
        format!("{}/{name}", self.own)
    }

    fn parts(&self, name: &str) -> Result<Option<Parts>, Failed> {
        let Some(text) = self.vault.read(&self.entry(name))? else {
            return Ok(None);
        };
        Parts::read(&text).map(Some).ok_or(Failed::Broken)
    }

    pub fn read(&self, name: &str) -> Result<Option<Secret>, Failed> {
        let Some(parts) = self.parts(name)? else {
            return Ok(None);
        };
        // With all the room at once, so that no copy is left behind while it grows.
        let mut all = Zeroizing::new(Vec::with_capacity(parts.count.min(64) * MOST));
        for number in 0..parts.count {
            let part = self.vault.read(&self.part(name, &parts.edition, number))?;
            all.extend_from_slice(&part.ok_or(Failed::Broken)?);
        }
        let text = std::str::from_utf8(&all).map_err(|_| Failed::Broken)?;
        Ok(Some(Zeroizing::new(text.to_owned())))
    }

    pub fn save(&self, name: &str, secret: &Secret) -> Result<(), Failed> {
        let parts = Parts {
            edition: edition()?,
            count: secret.len().div_ceil(MOST),
        };
        let done = || {
            for (number, part) in secret.as_bytes().chunks(MOST).enumerate() {
                let entry = self.part(name, &parts.edition, number);
                self.vault.write(&entry, part)?;
            }
            let which = format!("{} {}", parts.edition, parts.count);
            self.vault.write(&self.entry(name), which.as_bytes())
        };
        let done = done();
        let keep = match &done {
            Ok(()) => Some(parts.edition),
            Err(_) => self.parts(name).ok().flatten().map(|parts| parts.edition),
        };
        // It works without that, too, and there's another chance with the next one.
        let _ = self.sweep(name, keep.as_deref());
        done
    }

    pub fn forget(&self, name: &str) -> Result<(), Failed> {
        self.vault.delete(&self.entry(name))?;
        self.sweep(name, None)
    }

    /// Whether there is one.
    pub fn has(&self, name: &str) -> bool {
        self.parts(name).is_ok_and(|parts| parts.is_some())
    }

    fn part(&self, name: &str, edition: &str, number: usize) -> String {
        format!("{}/{edition}/{number}", self.entry(name))
    }

    /// Deletes the parts of every edition but one.
    fn sweep(&self, name: &str, keep: Option<&str>) -> Result<(), Failed> {
        let all = format!("{}/", self.entry(name));
        let keep = keep.map(|edition| format!("{all}{edition}/"));
        let mut swept = Ok(());
        for entry in self.vault.list(&all)? {
            if !keep.as_ref().is_some_and(|keep| entry.starts_with(keep)) {
                swept = swept.and(self.vault.delete(&entry));
            }
        }
        swept
    }
}

fn edition() -> Result<String, Failed> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|_| Failed::Other(0))?;
    Ok(bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    }))
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{ptr::null_mut, slice};
    use windows_sys::Win32::{
        Foundation::{ERROR_NOT_FOUND, GetLastError},
        Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
            CredEnumerateW, CredFree, CredReadW, CredWriteW,
        },
    };
    use zeroize::Zeroize as _;

    /// The one of the user who is signed in to Windows.
    pub struct Windows;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// None if it's just that there's nothing.
    fn failed() -> Option<Failed> {
        // SAFETY: it only reads a number.
        match unsafe { GetLastError() } {
            ERROR_NOT_FOUND => None,
            code => Some(Failed::Other(code)),
        }
    }

    impl Vault for Windows {
        fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Failed> {
            let (name, mut found) = (wide(name), null_mut::<CREDENTIALW>());
            // SAFETY: the name ends in a zero. What's found is there until it's freed, which
            // happens once, and has as many bytes as it says.
            unsafe {
                if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
                    return failed().map_or(Ok(None), Err);
                }
                let (start, size) = ((*found).CredentialBlob, (*found).CredentialBlobSize);
                let mut bytes = Zeroizing::new(Vec::new());
                if !start.is_null() {
                    let blob = slice::from_raw_parts_mut(start, size as usize);
                    bytes.reserve_exact(blob.len());
                    bytes.extend_from_slice(blob);
                    blob.zeroize();
                }
                CredFree(found.cast());
                Ok(Some(bytes))
            }
        }

        fn write(&self, name: &str, bytes: &[u8]) -> Result<(), Failed> {
            let (mut name, mut user) = (wide(name), wide(OWN));
            // SAFETY: all zeros is an empty one. Both texts end in a zero, and nothing is
            // written to what it points to.
            unsafe {
                let mut entry: CREDENTIALW = std::mem::zeroed();
                entry.Type = CRED_TYPE_GENERIC;
                entry.TargetName = name.as_mut_ptr();
                entry.UserName = user.as_mut_ptr();
                // Not for the user's other computers.
                entry.Persist = CRED_PERSIST_LOCAL_MACHINE;
                entry.CredentialBlob = bytes.as_ptr().cast_mut();
                entry.CredentialBlobSize = bytes.len() as u32;
                match CredWriteW(&entry, 0) {
                    0 => Err(failed().unwrap_or(Failed::Broken)),
                    _ => Ok(()),
                }
            }
        }

        fn delete(&self, name: &str) -> Result<(), Failed> {
            let name = wide(name);
            // SAFETY: the name ends in a zero.
            match unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } {
                0 => failed().map_or(Ok(()), Err),
                _ => Ok(()),
            }
        }

        fn list(&self, start: &str) -> Result<Vec<String>, Failed> {
            let filter = wide(&format!("{start}*"));
            let (mut count, mut found) = (0, null_mut::<*mut CREDENTIALW>());
            // SAFETY: the filter ends in a zero. What's found is there until it's freed,
            // which happens once. Each name ends in a zero, too.
            unsafe {
                if CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut found) == 0 {
                    return failed().map_or(Ok(Vec::new()), Err);
                }
                let mut names = Vec::new();
                for entry in slice::from_raw_parts(found, count as usize) {
                    let entry = &**entry;
                    if !entry.CredentialBlob.is_null() {
                        let size = entry.CredentialBlobSize as usize;
                        slice::from_raw_parts_mut(entry.CredentialBlob, size).zeroize();
                    }
                    let (name, mut end) = (entry.TargetName, 0);
                    while *name.add(end) != 0 {
                        end += 1;
                    }
                    let name = String::from_utf16_lossy(slice::from_raw_parts(name, end));
                    if entry.Type == CRED_TYPE_GENERIC && name.starts_with(start) {
                        names.push(name);
                    }
                }
                CredFree(found.cast());
                Ok(names)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
    };

    #[derive(Default)]
    struct Pretend {
        entries: RefCell<BTreeMap<String, Vec<u8>>>,
        /// How many more can be written.
        room: Cell<Option<usize>>,
    }

    impl Vault for Pretend {
        fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Failed> {
            Ok(self.entries.borrow().get(name).cloned().map(Zeroizing::new))
        }

        fn write(&self, name: &str, bytes: &[u8]) -> Result<(), Failed> {
            assert!(bytes.len() <= MOST);
            match self.room.get() {
                Some(0) => return Err(Failed::Other(8)),
                room => self.room.set(room.map(|room| room - 1)),
            }
            self.entries.borrow_mut().insert(name.into(), bytes.into());
            Ok(())
        }

        fn delete(&self, name: &str) -> Result<(), Failed> {
            self.entries.borrow_mut().remove(name);
            Ok(())
        }

        fn list(&self, start: &str) -> Result<Vec<String>, Failed> {
            let entries = self.entries.borrow();
            let names = entries.keys().filter(|name| name.starts_with(start));
            Ok(names.cloned().collect())
        }
    }

    fn secret(text: &str) -> Secret {
        Zeroizing::new(text.into())
    }

    /// Everything that's asked of them, with whatever keeps them.
    fn try_out<V: Vault>(ours: &SignIns<V>) {
        let text = |name: &str| ours.read(name).unwrap().map(|secret| (*secret).clone());
        let count = || ours.vault.list(&format!("{}/", ours.own)).unwrap().len();
        let long = "ü=&2; ".repeat(1500);
        assert!(!ours.has("one") && text("one").is_none());
        ours.forget("one").unwrap();
        ours.save("one", &secret(&long)).unwrap();
        ours.save("one 2", &secret("2")).unwrap();
        assert!(ours.has("one") && ours.has("one 2") && !ours.has("on"));
        assert_eq!(
            (text("one").unwrap(), text("one 2").unwrap()),
            (long, "2".into())
        );
        // 10,500 bytes are in five, and one more says which.
        assert_eq!(count(), 6 + 2);
        // A new one takes the place of the old one, and leaves nothing of it.
        ours.save("one", &secret("new")).unwrap();
        assert_eq!((text("one").unwrap(), count()), ("new".into(), 4));
        ours.forget("one").unwrap();
        assert!(!ours.has("one") && text("one").is_none() && ours.has("one 2"));
        assert_eq!((text("one 2").unwrap(), count()), ("2".into(), 2));
        ours.forget("one 2").unwrap();
        assert_eq!(count(), 0);
    }

    #[test]
    fn long_sign_ins_are_kept_in_parts() {
        try_out(&SignIns {
            vault: Pretend::default(),
            own: OWN,
        });
    }

    #[test]
    fn a_sign_in_stays_whole_if_another_cannot_be_saved() {
        let ours = SignIns {
            vault: Pretend::default(),
            own: OWN,
        };
        ours.save("one", &secret(&"1".repeat(6000))).unwrap();
        let before = ours.vault.entries.borrow().clone();
        for room in 0..4 {
            ours.vault.room.set(Some(room));
            let error = ours.save("one", &secret(&"2".repeat(6000))).unwrap_err();
            assert_eq!(error, Failed::Other(8));
            assert_eq!(*ours.vault.entries.borrow(), before);
        }
        // What's missing isn't made up.
        ours.vault.room.set(None);
        let part = ours.vault.list("Pica/one/").unwrap().remove(1);
        ours.vault.delete(&part).unwrap();
        assert_eq!(ours.read("one"), Err(Failed::Broken));
        let why = io::Error::from(Failed::Broken).to_string();
        assert!(why.contains("Connect again"), "{why}");
        ours.save("one", &secret("3")).unwrap();
        assert_eq!(ours.read("one").unwrap().unwrap().as_str(), "3");
    }

    /// With the real one, and entries that nothing else uses. Only runs if somebody wants it
    /// to, such as GitHub.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes to the user's Credential Manager"]
    fn the_real_credential_manager_works_like_that() {
        let _using = one_at_a_time();
        let ours = SignIns {
            vault: windows::Windows,
            own: "Pica test, can be deleted",
        };
        let sweep = || {
            for name in ours.vault.list(ours.own).unwrap() {
                ours.vault.delete(&name).unwrap();
            }
        };
        sweep();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| try_out(&ours)));
        sweep();
        done.unwrap();
    }
}
