//! Where a sign-in is kept: in the Keychain, or Windows' Credential Manager, and nowhere
//! else.

use crate::session::Secret;
use std::{
    io,
    sync::{Arc, Mutex},
};

#[cfg(windows)]
use crate::credentials::{OURS, one_at_a_time};
#[cfg(target_os = "macos")]
use crate::keychain::{OURS, one_at_a_time};

pub trait Store: Send + Sync {
    fn load(&self) -> io::Result<Option<Secret>>;
    fn save(&self, secret: &Secret) -> io::Result<()>;
    /// Whether there is one, without looking at it.
    fn has(&self) -> bool;
    fn forget(&self) -> io::Result<()>;
}

/// The one of our sign-ins that's called this, in the place that the system has for them.
/// Linux has none yet, so there it's forgotten with the program.
pub fn kept(name: &'static str) -> Arc<dyn Store> {
    #[cfg(any(target_os = "macos", windows))]
    return Arc::new(Kept(name));
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = name;
        Arc::<Memory>::default()
    }
}

#[cfg(any(target_os = "macos", windows))]
struct Kept(&'static str);

#[cfg(any(target_os = "macos", windows))]
impl Store for Kept {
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

/// A sign-in that's forgotten with the program.
#[derive(Default)]
pub struct Memory(Mutex<Option<Secret>>);

impl Store for Memory {
    fn load(&self) -> io::Result<Option<Secret>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, secret: &Secret) -> io::Result<()> {
        *self.0.lock().unwrap() = Some(secret.clone());
        Ok(())
    }

    fn has(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }

    fn forget(&self) -> io::Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}
