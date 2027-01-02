//! macOS, through AppKit.

use gpui::{App, SharedString, Window, WindowBackgroundAppearance};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSCursor, NSView, NSWindow};
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};
use std::path::PathBuf;
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};

/// Whether a window is drawn that's on no screen.
pub const DRAWS_UNSEEN: bool = true;
/// Whether the toolbar is also the title of the window.
pub const OWN_TITLE: bool = true;
/// Whether menus are at the top of the screen.
pub const HAS_MENU_BAR: bool = true;
/// What to call the app that shows files, doing that, and this computer.
pub const FILES: &str = "Finder";
pub const SHOW_FILE: &str = "Show in Finder";
pub const COMPUTER: &str = "this Mac";
/// Where sign-ins are kept.
pub const SAFE: &str = "this Mac's Keychain";
/// What opens the developer tools of a browser.
pub const TOOLS: &str = "⌥⌘I";
pub const BACKGROUND: WindowBackgroundAppearance = WindowBackgroundAppearance::Opaque;

/// Shortcuts are written the way they are on a Mac.
pub fn key(key: &'static str) -> &'static str {
    key
}

/// So are those that are mentioned.
pub fn with_keys(words: SharedString) -> SharedString {
    words
}

/// Where the library is, unless it's said to be elsewhere.
pub fn library() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Library/Application Support/Pica"))
}

/// The user's folder for pictures.
pub fn pictures() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join("Pictures"))
}

/// Keeps the Mac from going to sleep for as long as it's there.
pub struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Awake {
    pub fn new(why: &str) -> Self {
        Self::with(NSActivityOptions::UserInitiated, why)
    }

    /// The display stays on, too.
    pub fn with_display(why: &str) -> Self {
        let options =
            NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled;
        Self::with(options, why)
    }

    fn with(options: NSActivityOptions, why: &str) -> Self {
        let process = NSProcessInfo::processInfo();
        Self(process.beginActivityWithOptions_reason(options, &NSString::from_str(why)))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: it came from there, and ends only once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

/// Hides the mouse until it moves.
pub fn hide_mouse(_: &Window, _: &mut App) {
    NSCursor::setHiddenUntilMouseMoves(true);
}

/// Covers the whole screen, or no longer.
pub fn fill_screen(window: &Window, full: bool) {
    if !window.is_fullscreen() && window.is_simple_fullscreen() != full {
        window.toggle_simple_fullscreen();
    }
}

/// How much of the top of the screen is taken by its camera, in points.
pub fn notch(window: &Window) -> f32 {
    if !window.is_simple_fullscreen() {
        return 0.0;
    }
    let screen = native(window).and_then(|window| window.screen());
    screen.map_or(0.0, |screen| screen.safeAreaInsets().top as f32)
}

/// What AppKit knows the window as.
pub fn native(window: &Window) -> Option<Retained<NSWindow>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    // SAFETY: the view is alive as long as the window, which is borrowed here.
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()
}
