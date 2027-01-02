//! Videos that the user has: what they say about themselves, still pictures of them, and
//! playing them. Those that Pica makes are in [`crate::video`].

/// Other systems' way, which can be tried here, too.
#[cfg(all(test, feature = "watch", target_os = "macos"))]
#[path = "clips/other.rs"]
#[allow(dead_code, reason = "the tests only need some of it")]
mod elsewhere;
#[cfg_attr(target_os = "macos", path = "clips/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "clips/other.rs")]
mod own;

use crate::{
    dates,
    media::{self, Details},
};
use anyhow::Result;
pub(crate) use own::still;
pub use own::{Clip, Playing, Reading, about};
use pica_edit::Surface;
use std::path::Path;

/// Where the picture that stands for a video is from, in seconds. By then, it has begun,
/// and the camera has come to rest.
const EARLY: f64 = 1.0;

/// Gets each picture of a video as it comes. They're in Display P3, like all pictures
/// here.
pub type Screen = Box<dyn FnMut(Surface) -> Result<()> + Send>;

/// What a video says about itself.
pub struct About {
    pub details: Details,
    /// What the moving part of a Live Photo has in common with the photo.
    pub pairing: Option<String>,
}

/// How large pictures are if they're no longer than this on either side.
fn fit((width, height): (u32, u32), longest: u32) -> (u32, u32) {
    let scale = (longest as f64 / width.max(height) as f64).min(1.0);
    // Half of a color can't be stored.
    let even = |side: u32| ((side as f64 * scale / 2.0).round() as u32 * 2).max(2);
    (even(width), even(height))
}

/// Understands what a video says, which is a name and a text each time. `made` is when it
/// says it was made, in milliseconds from 1970 in the world's time.
fn understood(
    path: &Path,
    size: (u32, u32),
    seconds: f64,
    says: impl IntoIterator<Item = (String, String)>,
    made: Option<i64>,
) -> About {
    let mut details = Details {
        width: size.0,
        height: size.1,
        seconds: Some(seconds),
        ..Details::default()
    };
    let (mut pairing, mut make, mut model) = (None, None, None);
    for (name, text) in says {
        let text = text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        // Those of QuickTime, and what phones with Android write instead.
        match &*name {
            "mdta/com.apple.quicktime.creationdate" => {
                if let Some((taken, zone)) = dates::from_iso(&text) {
                    (details.taken, details.zone) = (Some(taken), zone);
                }
            }
            "mdta/com.apple.quicktime.location.ISO6709" | "udta/%A9xyz" => {
                if let Some((latitude, longitude)) = pica_cloud::iso_6709(&text) {
                    (details.latitude, details.longitude) = (Some(latitude), Some(longitude));
                }
            }
            "mdta/com.apple.quicktime.make" | "udta/%A9mak" => make = Some(text),
            "mdta/com.apple.quicktime.model" | "udta/%A9mod" | "mdta/com.android.model" => {
                model = Some(text);
            }
            "mdta/com.apple.quicktime.content.identifier" => pairing = Some(text),
            _ => {}
        }
    }
    details.camera = media::camera(make, model);
    if details.taken.is_none() {
        // That's in the world's time, or what the camera takes for it, so the name of the
        // file is better.
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let made = made.filter(|_| dates::from_name(&name).is_none());
        // Cameras without a clock say 1904 or 1970.
        let year = 365 * 86_400_000;
        details.taken = made.filter(|made| *made > year).and_then(dates::local);
    }
    About { details, pairing }
}

#[cfg(all(test, feature = "watch"))]
mod tests {
    use super::*;
    use crate::watch::{describe, film};

    #[test]
    fn a_video_says_when_and_where_it_was_filmed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("IMG_1.mov");
        let red_later = |at: f64| if at < 0.5 { [0; 3] } else { [200, 30, 30] };
        film(&path, (320, 180), 2.0, None, red_later).unwrap();
        let says = [
            (
                "com.apple.quicktime.creationdate",
                "2024-05-01T21:34:56+0900",
            ),
            (
                "com.apple.quicktime.location.ISO6709",
                "+35.6586+139.7454+024.000/",
            ),
            ("com.apple.quicktime.make", "Apple"),
            ("com.apple.quicktime.model", "iPhone 15 Pro"),
            ("com.apple.quicktime.content.identifier", "0A1B-2C3D"),
        ];
        describe(&path, &says, true).unwrap();
        let About { details, pairing } = about(&path).unwrap();
        // It was filmed upright, so that's how it's shown.
        assert_eq!((details.width, details.height), (180, 320));
        assert!((details.seconds.unwrap() - 2.0).abs() < 0.02);
        let taken = dates::from_name("2024-05-01 21.34.56");
        assert_eq!((details.taken, details.zone), (taken, Some(540)));
        assert_eq!(
            details.latitude.zip(details.longitude),
            Some((35.6586, 139.7454))
        );
        assert_eq!(details.camera.as_deref(), Some("iPhone 15 Pro"));
        assert_eq!(pairing.as_deref(), Some("0A1B-2C3D"));

        // Not its first picture, which is black.
        let opened = media::open(&path, 160).unwrap();
        assert_eq!((opened.pixels.width, opened.pixels.height), (90, 160));
        assert_eq!(opened.full, (180, 320));
        let [r, g, b] = opened.pixels.at(40, 80);
        assert!(r > 150 && g < 80 && b < 80, "{r} {g} {b}");
        let reading = media::read(&path).unwrap();
        let thumb = media::open_thumb(&reading.thumb.unwrap()).unwrap();
        assert_eq!((thumb.width, thumb.height), (180, 320));
    }

    #[test]
    fn a_video_without_a_date_has_that_of_its_file() {
        let folder = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let path = folder.path().join(name);
            film(&path, (64, 64), 0.1, None, |_| [90; 3]).unwrap()
        };
        // It was just made, and says so.
        let taken = about(&make("a.mp4")).unwrap().details.taken.unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
        assert!((dates::local(now).unwrap() - taken).abs() < 60_000);
        // What the name says is when it was there, and not in the world's time.
        let named = make("VID_20240501_213456.mp4");
        assert_eq!(about(&named).unwrap().details.taken, None);
    }

    #[test]
    fn what_cant_be_played_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.mov");
        std::fs::write(&path, "once upon a time").unwrap();
        for error in [
            about(&path).err().unwrap(),
            Clip::open(&path, None).err().unwrap(),
            media::open(&path, 100).err().unwrap(),
        ] {
            assert!(
                error.to_string().contains("“notes.mov” can't be played"),
                "{error}"
            );
        }
    }
}
