//! Linux, through what all desktops have in common.

pub use super::other::{
    COMPUTER, DRAWS_UNSEEN, HAS_MENU_BAR, OWN_TITLE, TOOLS, fill_screen, key, library, notch,
    pictures, with_keys,
};
use gpui::WindowBackgroundAppearance;
use std::{
    sync::mpsc::{Sender, channel},
    thread,
};
use zbus::Connection;

/// GPUI only does that by itself, while somebody types. So it stays.
pub fn hide_mouse() {}

/// Photos are in the same picture as what GPUI draws.
pub const BACKGROUND: WindowBackgroundAppearance = WindowBackgroundAppearance::Opaque;
/// What to call the app that shows files, and doing that.
pub const FILES: &str = "Files";
pub const SHOW_FILE: &str = "Show in Files";
/// Where sign-ins would be kept.
pub const SAFE: &str = "your keyring";

/// Keeps the screen on for as long as it's there.
pub struct Awake {
    /// Nothing is ever sent. The other side waits for this to go away.
    _until: Sender<()>,
}

impl Awake {
    pub fn new(why: &'static str) -> Self {
        let (until, gone) = channel();
        // Nobody waits for the desktop. Without an answer, the screen goes dark.
        thread::spawn(move || {
            let (name, path) = (
                "org.freedesktop.ScreenSaver",
                "/org/freedesktop/ScreenSaver",
            );
            let asked = futures::executor::block_on(async {
                let desktop = Connection::session().await?;
                let what = ("Pica", why);
                desktop
                    .call_method(Some(name), path, Some(name), "Inhibit", &what)
                    .await?;
                zbus::Result::Ok(desktop)
            });
            // It counts for as long as there's a connection.
            if let Ok(_desktop) = asked {
                let _ = gone.recv();
            }
        });
        Self { _until: until }
    }

    pub fn with_display(why: &'static str) -> Self {
        Self::new(why)
    }
}
