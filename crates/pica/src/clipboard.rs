//! Photos and words on the clipboard, for other apps.

#[cfg_attr(target_os = "macos", path = "clipboard/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "clipboard/other.rs")]
mod system;

use crate::{text, window::Pica};
use gpui::{ClipboardItem, Context};
use pica_library::Recipe;
pub use system::Clipboard;

/// More than that is a job for exporting. Each gets a file.
const MOST: usize = 200;

/// Puts words on the clipboard.
pub fn copy_words(words: String, cx: &mut Context<Pica>) {
    // While the app works by itself, the clipboard is the user's.
    if cfg!(feature = "shot") {
        println!("copied: {words}");
    } else {
        cx.write_to_clipboard(ClipboardItem::new_string(words));
    }
}

impl Pica {
    /// Puts photos on the clipboard as soon as they're ready.
    pub fn copy_photos(&mut self, photos: Vec<u32>, recipe: Recipe, cx: &mut Context<Self>) {
        if photos.len() > MOST {
            let most = text::photos(MOST as u32);
            self.say(format!("Only {most} fit on the clipboard. Export them"), cx);
        } else if !photos.is_empty() {
            self.clipboard.expect();
            self.library.copy(photos, recipe);
        }
    }

    pub fn follow_copied(&mut self, cx: &mut Context<Self>) {
        // If something else was copied meanwhile, that's what the user wants to paste.
        if let Some(copied) = self.library.take_copied()
            && self.clipboard.is_expecting()
            && !copied.files.is_empty()
            && self.clipboard.put(&copied)
        {
            let words = match copied.files.len() {
                1 => "Photo copied".into(),
                more => format!("{} copied", text::photos(more as u32)),
            };
            self.say(words, cx);
        }
    }
}
