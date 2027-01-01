//! What Google Photos says about a photo, in our words.

use super::wire::Fields;
use crate::{Digest, Item, camera, tidy};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as BASE64};
use serde::{Deserialize, Serialize};

/// What's kept of a photo until the next list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Has the same for every copy of a photo. Changes ask for this.
    pub twin: String,
    /// Only here for an album. The photo itself is another entry.
    pub copy: bool,
    pub album: Option<String>,
    pub name: String,
    pub size: u64,
    /// In base 64.
    pub sha1: Option<String>,
    pub taken: Option<i64>,
    pub uploaded: Option<i64>,
    pub width: u32,
    pub height: u32,
    /// How long it is, if it's a video.
    pub seconds: Option<f64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub exposure: Option<f32>,
    pub aperture: Option<f32>,
    pub iso: Option<u32>,
    pub focal_length: Option<f32>,
    pub position: Option<(f64, f64)>,
    /// An ID and a name.
    pub place: Option<(String, String)>,
    pub favorite: bool,
    pub hidden: bool,
    pub trashed: bool,
    pub reduced: bool,
    /// Has a clip, maybe in the same file.
    pub moves: bool,
}

/// What a photo is called in the catalog. Some requests want one part, and some
/// the other.
pub fn id(key: &str, twin: &str) -> String {
    format!("{key}:{twin}")
}

pub fn split(id: &str) -> Option<(&str, &str)> {
    let (key, twin) = id.split_once(':')?;
    (is_key(key) && !twin.is_empty()).then_some((key, twin))
}

/// Keys become parts of addresses, so they must be nothing else.
pub fn is_key(key: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
    !key.is_empty() && key.bytes().all(plain)
}

/// What a photo's twin is called unless Google says something else.
pub fn twin(sha1: &[u8]) -> String {
    BASE64.encode(sha1)
}

/// The key of something in a list, and what it is if it's a photo of the user's
/// own.
pub fn read<'a>(item: Fields<'a>) -> Option<(&'a str, Option<Entry>)> {
    let key = item.text(&[1]).filter(|key| is_key(key))?;
    let about = item.at(&[2]).unwrap_or_default();
    // Both kinds have a picture, which says how it was taken.
    let video = item.at(&[5, 3]);
    let shot = item.at(if video.is_some() {
        &[5, 3, 2, 9]
    } else {
        &[5, 2, 1, 9]
    });
    let shot = shot.unwrap_or_default();
    let is = |path: &[u32]| about.int(path) == Some(1);
    // Of the user's own, rather than of someone who shares theirs. What's in the
    // locked folder stays there.
    let own = about.int(&[30, 1]).unwrap_or(1) == 1 && !is(&[39, 1]);
    if !own || !(video.is_some() || item.has(&[5, 2])) {
        return Some((key, None));
    }
    let sha1 = about.bytes(&[13, 1]).filter(|sum| sum.len() == 20);
    let text = |path: &[u32]| shot.text(path).and_then(tidy);
    let positive = |path: &[u32]| {
        let number = shot.fraction(path)?;
        (number.is_finite() && number > 0.0).then_some(number)
    };
    let pixels = |moving: u32, still: u32| {
        let moving = video.and_then(|video| video.int(&[4, moving]));
        let pixels = moving.or_else(|| shot.int(&[still]));
        pixels.and_then(|n| n.try_into().ok()).unwrap_or(0)
    };
    let date = |path: &[u32]| about.int(path).map(|n| n as i64);
    let zone = about.int(&[8]).map_or(0, |n| n as i64);
    let place = item.at(&[17, 5]).unwrap_or_default();
    let entry = Entry {
        twin: match (about.text(&[21, 1]), sha1) {
            (Some(twin), _) => twin.to_owned(),
            (None, Some(sha1)) => twin(sha1),
            (None, None) => key.to_owned(),
        },
        copy: about.all(5).any(|trait_| trait_.int(&[1]) == Some(27)),
        album: about.text(&[1, 1]).map(str::to_owned),
        name: about.text(&[4]).and_then(tidy).unwrap_or_default(),
        size: about.int(&[10]).unwrap_or(0),
        sha1: sha1.map(twin),
        taken: date(&[7]).map(|utc| utc.saturating_add(offset(zone))),
        uploaded: date(&[9]),
        width: pixels(4, 1),
        height: pixels(5, 2),
        seconds: video.map(|video| video.int(&[4, 1]).unwrap_or(0) as f64 / 1000.0),
        camera: camera(text(&[5, 1]), text(&[5, 2])),
        lens: text(&[5, 3]),
        exposure: positive(&[5, 7]),
        aperture: positive(&[5, 5]),
        iso: shot.int(&[5, 6]).and_then(|n| n.try_into().ok()),
        focal_length: positive(&[5, 4]),
        position: position(item),
        place: place
            .text(&[3])
            .zip(place.text(&[2, 1]).and_then(tidy))
            .map(|(id, name)| (id.to_owned(), name)),
        favorite: is(&[31, 1]),
        hidden: is(&[29, 1]),
        trashed: about.int(&[16, 3]).is_some_and(|when| when > 0),
        reduced: about.int(&[35, 3]).is_some_and(|quality| quality != 2),
        moves: item.has(&[5, 5, 2, 4]),
    };
    Some((key, Some(entry)))
}

/// How far a clock is from UTC, in milliseconds. That's what the app calls it,
/// but it couldn't be tried on a real library, and other units would be too
/// small to make sense.
fn offset(zone: i64) -> i64 {
    match zone.abs() {
        0..=840 => zone * 60_000,
        841..=50_400 => zone * 1000,
        50_401..=50_400_000 => zone,
        _ => 0,
    }
}

fn position(item: Fields) -> Option<(f64, f64)> {
    let degrees = |field| Some(f64::from(item.int(&[17, 1, field])? as i32) / 1e7);
    let (latitude, longitude) = (degrees(1)?, degrees(2)?);
    let known = latitude.abs() <= 90.0 && longitude.abs() <= 180.0;
    (known && (latitude, longitude) != (0.0, 0.0)).then_some((latitude, longitude))
}

impl Entry {
    pub fn digest(&self) -> Option<[u8; 20]> {
        BASE64.decode(self.sha1.as_ref()?).ok()?.try_into().ok()
    }

    /// The fractions are only meant to be so exact.
    pub fn item(&self, key: &str) -> Item {
        let exact = |n: Option<f32>| n.and_then(|n| n.to_string().parse().ok());
        Item {
            id: id(key, &self.twin),
            name: match self.name.is_empty() {
                true => "Untitled".into(),
                false => self.name.clone(),
            },
            size: self.size,
            digest: self.digest().map(Digest::Sha1),
            taken: self.taken,
            uploaded: self.uploaded,
            width: self.width,
            height: self.height,
            seconds: self.seconds,
            camera: self.camera.clone(),
            lens: self.lens.clone(),
            exposure: exact(self.exposure),
            aperture: exact(self.aperture),
            iso: self.iso.filter(|iso| *iso > 0),
            focal_length: exact(self.focal_length),
            position: self.position,
            favorite: self.favorite,
            hidden: self.hidden,
            trashed: self.trashed,
            reduced: self.reduced,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::wire::Message, *};

    fn at(path: &[u32], inner: Message) -> Message {
        path.iter()
            .rev()
            .fold(inner, |inner, n| Message::default().message(*n, &inner))
    }

    fn whole(about: Message) -> Message {
        let camera = Message::default().text(1, "Canon").text(2, "Canon EOS R5");
        let still = Message::default().int(1, 6000).int(2, 4000);
        let still = still.message(5, &camera.int(6, 200));
        Message::default()
            .text(1, "AF1Qip_x-1")
            .message(2, &about)
            .message(5, &at(&[2, 1, 9], still))
    }

    fn entry(message: Message) -> Option<Entry> {
        let fields = Fields::new(message.as_bytes()).unwrap();
        read(fields).unwrap().1
    }

    #[test]
    fn a_photo_is_described() {
        let about = Message::default()
            .text(4, "IMG_1.HEIC")
            .int(7, 1_700_000_000_000)
            .int(8, -3_600_000i64 as u64)
            .int(9, 1_700_000_100_000)
            .int(10, 1234)
            .message(13, &Message::default().bytes(1, &[0xfb; 20]))
            .message(29, &Message::default().int(1, 1))
            .message(31, &Message::default().int(1, 1))
            .message(35, &Message::default().int(3, 2));
        let read = entry(whole(about)).unwrap();
        let item = read.item("AF1Qip_x-1");
        // The checksum stands in for a missing twin.
        let twin = "-_v7-_v7-_v7-_v7-_v7-_v7-_s";
        assert_eq!(item.id, format!("AF1Qip_x-1:{twin}"));
        assert_eq!(split(&item.id), Some(("AF1Qip_x-1", twin)));
        assert_eq!(item.digest, Some(Digest::Sha1([0xfb; 20])));
        assert_eq!(item.taken, Some(1_700_000_000_000 - 3_600_000));
        assert_eq!((item.width, item.height, item.iso), (6000, 4000, Some(200)));
        assert_eq!(item.camera.as_deref(), Some("Canon EOS R5"));
        assert!(item.favorite && item.hidden && !item.trashed && !item.reduced);
        let text = serde_json::to_string(&read).unwrap();
        assert_eq!(serde_json::from_str::<Entry>(&text).unwrap(), read);
    }

    #[test]
    fn a_video_is_described() {
        let video = |about: Message| {
            let camera = Message::default().text(1, "Apple").text(2, "iPhone 15");
            let shot = Message::default().int(1, 960).int(2, 540);
            let shot = shot.message(5, &camera);
            let still = Message::default().message(9, &shot);
            let kind = Message::default().message(2, &still).message(4, &about);
            Message::default()
                .text(1, "AF1Qip_x-1")
                .message(2, &Message::default().text(4, "IMG_2.MOV").int(10, 9000))
                .message(5, &Message::default().int(1, 2).message(3, &kind))
        };
        let about = Message::default().int(1, 12_500).int(4, 3840).int(5, 2160);
        let item = entry(video(about)).unwrap().item("AF1Qip_x-1");
        assert_eq!((&*item.name, item.size), ("IMG_2.MOV", 9000));
        assert_eq!(item.seconds, Some(12.5));
        assert_eq!((item.width, item.height), (3840, 2160));
        assert_eq!(item.camera.as_deref(), Some("Apple iPhone 15"));
        // Google may not have looked at it yet.
        let item = entry(video(Message::default())).unwrap().item("x");
        assert_eq!((item.seconds, item.width), (Some(0.0), 960));
    }

    #[test]
    fn only_the_users_own_photos_count() {
        let said =
            |field, sub, n| Message::default().message(field, &Message::default().int(sub, n));
        assert!(entry(whole(said(30, 1, 1))).is_some());
        // A partner's, and in the locked folder.
        assert!(entry(whole(said(30, 1, 3))).is_none());
        assert!(entry(whole(said(39, 1, 1))).is_none());
        // An album has keys, too, but nothing to look at.
        let other = Message::default().text(1, "AF1Qip_x-1");
        assert!(entry(other.message(5, &Message::default())).is_none());
        let copy = entry(whole(said(5, 1, 27))).unwrap();
        assert!(copy.copy);
        // Something that would lead elsewhere isn't a key.
        let odd = Message::default().text(1, "../x");
        assert!(read(Fields::new(odd.as_bytes()).unwrap()).is_none());
        assert_eq!(split("../x:y"), None);
    }

    #[test]
    fn clocks_can_be_ahead_in_any_unit() {
        assert_eq!([120, 7200, 7_200_000].map(offset), [7_200_000; 3]);
        assert_eq!([0, i64::MAX, i64::MIN + 1].map(offset), [0; 3]);
    }

    #[test]
    fn a_position_can_be_south_and_west() {
        let place = |a: i32, b: i32| {
            // As fixed fields, which is how they come.
            let mut data = vec![0x0d];
            data.extend(a.to_le_bytes());
            data.push(0x15);
            data.extend(b.to_le_bytes());
            let place = Message::default().bytes(1, &data);
            let message = Message::default().message(17, &place);
            position(Fields::new(message.as_bytes()).unwrap())
        };
        assert_eq!(
            place(-338_688_000, -1_512_093_000),
            Some((-33.8688, -151.2093))
        );
        assert_eq!(place(0, 0), None);
        assert_eq!(place(1_000_000_000, 0), None);
    }
}
