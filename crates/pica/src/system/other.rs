//! What Linux and Windows have in common, through GPUI.

use gpui::{SharedString, Window};
use std::{cell::Cell, path::PathBuf};

/// Whether a window is drawn that's on no screen.
pub const DRAWS_UNSEEN: bool = false;
/// Whether the toolbar is also the title of the window.
pub const OWN_TITLE: bool = false;
/// Whether menus are somewhere outside of the window.
pub const HAS_MENU_BAR: bool = false;
/// What to call this computer.
pub const COMPUTER: &str = "this computer";
/// What opens the developer tools of a browser.
pub const TOOLS: &str = "F12";

/// A shortcut of a Mac, with the key that's for the same here. There's a fixed number of
/// them, which stay for as long as the app runs.
pub fn key(key: &'static str) -> &'static str {
    match key.contains("cmd-") {
        true => key.replace("cmd-", "ctrl-").leak(),
        false => key,
    }
}

/// Words that mention shortcuts of a Mac, with what's written on the keys here.
pub fn with_keys(words: SharedString) -> SharedString {
    const SIGNS: [(char, &str); 4] = [
        ('⌘', "Ctrl+"),
        ('⌥', "Alt+"),
        ('⇧', "Shift+"),
        ('⌫', "Backspace"),
    ];
    if !words.contains(|letter| SIGNS.iter().any(|sign| sign.0 == letter)) {
        return words;
    }
    let mut own = words.to_string();
    for (sign, name) in SIGNS {
        own = own.replace(sign, name);
    }
    own.into()
}

/// Where the library is, unless it's said to be elsewhere. It's too large for what Windows
/// takes along to other computers.
pub fn library() -> Option<PathBuf> {
    let name = if cfg!(windows) { "Pica" } else { "pica" };
    Some(dirs::data_local_dir()?.join(name))
}

/// The user's folder for pictures.
pub fn pictures() -> Option<PathBuf> {
    dirs::picture_dir().or_else(|| Some(std::env::home_dir()?.join("Pictures")))
}

thread_local! {
    /// The window fills the screen because of [`fill_screen`].
    static FILLED: Cell<bool> = const { Cell::new(false) };
}

/// GPUI only does that by itself, while somebody types. So it stays.
pub fn hide_mouse() {}

/// Covers the whole screen, or no longer.
pub fn fill_screen(window: &Window, full: bool) {
    if window.is_fullscreen() != full && (full || FILLED.get()) {
        window.toggle_fullscreen();
        FILLED.set(full);
    }
}

/// No screen has its camera in the picture.
pub fn notch(_: &Window) -> f32 {
    0.0
}
