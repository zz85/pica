//! The clipboard of macOS.

use objc2::{AnyThread, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use pica_library::Copied;

pub struct Clipboard {
    board: Retained<NSPasteboard>,
    /// What had been copied anywhere when photos were asked for, by its number.
    before: Option<isize>,
}

impl Default for Clipboard {
    fn default() -> Self {
        // While the app works by itself, the clipboard is the user's.
        let board = match cfg!(any(feature = "shot", test)) {
            true => NSPasteboard::pasteboardWithUniqueName(),
            false => NSPasteboard::generalPasteboard(),
        };
        Self {
            board,
            before: None,
        }
    }
}

impl Clipboard {
    /// Goes up with everything that's copied anywhere.
    pub fn number(&self) -> isize {
        self.board.changeCount()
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

    /// Puts files there, as Finder does. Of a single photo, there's also the picture,
    /// for apps that don't take files.
    pub fn put(&self, copied: &Copied) -> bool {
        let mut items = Vec::new();
        for file in &copied.files {
            let item = NSPasteboardItem::init(NSPasteboardItem::alloc());
            let url = NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy()));
            let Some(url) = url.absoluteString() else {
                return false;
            };
            // SAFETY: the name is a constant set up by the framework.
            item.setString_forType(&url, unsafe { NSPasteboardTypeFileURL });
            if let Some((kind, bytes)) = &copied.picture {
                item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(kind));
            }
            let item: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
                ProtocolObject::from_retained(item);
            items.push(item);
        }
        self.board.clearContents();
        self.board
            .writeObjects(&NSArray::from_retained_slice(&items))
    }
}

/// One with a name of its own would stay around.
#[cfg(any(feature = "shot", test))]
impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: that's a method of every pasteboard, without arguments.
        unsafe { objc2::msg_send![&self.board, releaseGlobally] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::NSPasteboardTypeString;

    fn read(clipboard: &Clipboard) -> Vec<(String, Option<Vec<u8>>)> {
        let items = clipboard.board.pasteboardItems().unwrap();
        let read = |item: Retained<NSPasteboardItem>| {
            // SAFETY: the name is a constant set up by the framework.
            let url = item
                .stringForType(unsafe { NSPasteboardTypeFileURL })
                .unwrap();
            let picture = item.dataForType(&NSString::from_str("public.jpeg"));
            (url.to_string(), picture.map(|data| data.to_vec()))
        };
        items.iter().map(read).collect()
    }

    #[test]
    fn photos_are_copied_like_files() {
        let mut clipboard = Clipboard::default();
        let one = Copied {
            files: vec!["/tmp/Sea & sky.jpg".into()],
            picture: Some(("public.jpeg", vec![1, 2, 3])),
        };
        clipboard.expect();
        assert!(clipboard.is_expecting() && !clipboard.is_expecting());
        assert!(clipboard.put(&one));
        let url = "file:///tmp/Sea%20&%20sky.jpg".to_owned();
        assert_eq!(read(&clipboard), [(url, Some(vec![1, 2, 3]))]);

        let two = Copied {
            files: vec!["/tmp/a.jpg".into(), "/tmp/b.heic".into()],
            picture: None,
        };
        assert!(clipboard.put(&two));
        let url = |name: &str| (format!("file:///tmp/{name}"), None);
        assert_eq!(read(&clipboard), [url("a.jpg"), url("b.heic")]);

        // Another app was quicker.
        clipboard.expect();
        clipboard.board.clearContents();
        // SAFETY: as above.
        let kind = unsafe { NSPasteboardTypeString };
        clipboard
            .board
            .setString_forType(&NSString::from_str("words"), kind);
        assert!(!clipboard.is_expecting());
    }
}
