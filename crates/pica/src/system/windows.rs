//! Windows, through its own functions.

pub use super::other::{
    COMPUTER, DRAWS_UNSEEN, HAS_MENU_BAR, OWN_TITLE, TOOLS, fill_screen, key, library, notch,
    pictures, with_keys,
};
use gpui::{App, Window, WindowBackgroundAppearance};
use std::cell::Cell;
use windows::Win32::UI::WindowsAndMessaging::SetCursor;
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// Photos are in a layer below GPUI's.
pub const BACKGROUND: WindowBackgroundAppearance = WindowBackgroundAppearance::Transparent;
/// What to call the app that shows files, and doing that.
pub const FILES: &str = "File Explorer";
pub const SHOW_FILE: &str = "Show in File Explorer";
/// Where sign-ins are kept.
pub const SAFE: &str = "Windows' Credential Manager";

/// Pica has no console. What it says goes to the one it was started from, if any.
pub fn join_console() {
    // SAFETY: it only takes that number.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Hides the mouse until it moves, because then GPUI gives it a shape again.
pub fn hide_mouse(_: &Window, _: &mut App) {
    // SAFETY: it's the thread with the window, and there's none to give back.
    unsafe { SetCursor(None) };
}

thread_local! {
    /// How many want the computer to stay awake, and how many the display.
    static WANTED: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

fn tell((computer, display): (u32, u32)) {
    WANTED.set((computer, display));
    let mut state = ES_CONTINUOUS;
    if computer > 0 {
        state |= ES_SYSTEM_REQUIRED;
    }
    if display > 0 {
        state |= ES_DISPLAY_REQUIRED;
    }
    // SAFETY: it only takes that number. It counts for this thread, which is always the one
    // with the window.
    unsafe { SetThreadExecutionState(state) };
}

/// Keeps the computer from going to sleep for as long as it's there.
pub struct Awake {
    display: bool,
}

impl Awake {
    pub fn new(_: &'static str) -> Self {
        let (computer, display) = WANTED.get();
        tell((computer + 1, display));
        Self { display: false }
    }

    /// The display stays on, too.
    pub fn with_display(_: &'static str) -> Self {
        let (computer, display) = WANTED.get();
        tell((computer + 1, display + 1));
        Self { display: true }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        let (computer, display) = WANTED.get();
        tell((computer - 1, display - u32::from(self.display)));
    }
}
