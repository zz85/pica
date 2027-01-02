//! The clipboard of Linux and Windows.

use pica_library::Copied;

#[derive(Default)]
pub struct Clipboard {
    /// It has to stay, because on Linux others get what was copied from here.
    board: Option<arboard::Clipboard>,
    /// What had been copied anywhere when photos were asked for, by its number.
    before: Option<isize>,
}

impl Clipboard {
    /// Goes up with everything that's copied anywhere, if the system says so.
    pub fn number(&self) -> isize {
        #[cfg(windows)]
        // SAFETY: it takes nothing and can always be called.
        return unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
            as isize;
        #[cfg(not(windows))]
        0
    }

    /// Notes that photos are on their way.
    pub fn expect(&mut self) {
        self.before = Some(self.number());
    }

    /// Whether they still are, and nothing was copied since then.
    pub fn is_expecting(&mut self) -> bool {
        self.before.take() == Some(self.number())
    }

    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.before.is_some()
    }

    /// Puts files there, as file managers do.
    pub fn put(&mut self, copied: &Copied) -> bool {
        // While the app works by itself, the clipboard is the user's.
        if cfg!(any(feature = "shot", test)) {
            return true;
        }
        if self.board.is_none() {
            self.board = arboard::Clipboard::new().ok();
        }
        let board = self.board.as_mut();
        board.is_some_and(|board| board.set().file_list(&copied.files).is_ok())
    }
}
