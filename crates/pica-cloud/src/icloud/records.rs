//! What iCloud's records say.
//!
//! A photo is two of them: a "master" is the file that came from the camera, and an
//! "asset" is the photo in the library, with the user's changes. Albums are a third
//! kind, and a fourth ties photos to them.

use crate::{Item, tidy};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

/// What a list asks for. Without iCloud's own pictures, because a link comes with each of
/// them. The original's can't be avoided, because its size is next to it.
pub const LISTED: &[&str] = &[
    "recordName",
    "recordType",
    "recordChangeTag",
    "isDeleted",
    "isExpunged",
    "filenameEnc",
    "itemType",
    "originalOrientation",
    "resOriginalRes",
    "resOriginalWidth",
    "resOriginalHeight",
    "resOriginalVidComplFileType",
    "resJPEGThumbWidth",
    "resJPEGThumbHeight",
    "resJPEGFullWidth",
    "resJPEGFullHeight",
    "masterRef",
    "remappedRef",
    "assetDate",
    "addedDate",
    "timeZoneOffset",
    "duration",
    "isFavorite",
    "isHidden",
    "burstId",
    "burstFlags",
    "locationEnc",
    "locationV2Enc",
    "locationLatitude",
    "locationLongitude",
    "albumNameEnc",
    "albumName",
    "albumType",
    "parentId",
    "containerId",
    "itemId",
];

/// What has links to one photo, in every size there is.
pub const LINKED: &[&str] = &[
    "recordName",
    "recordType",
    "itemType",
    "masterRef",
    "resOriginalRes",
    "resOriginalWidth",
    "resOriginalHeight",
    "resOriginalVidComplRes",
    "resOriginalVidComplFileType",
    "resJPEGThumbRes",
    "resJPEGThumbWidth",
    "resJPEGThumbHeight",
    "resJPEGMedRes",
    "resJPEGMedWidth",
    "resJPEGMedHeight",
    "resJPEGLargeRes",
    "resJPEGLargeWidth",
    "resJPEGLargeHeight",
    "resJPEGFullRes",
    "resJPEGFullWidth",
    "resJPEGFullHeight",
];

pub const ASSET: &str = "CPLAsset";
pub const MASTER: &str = "CPLMaster";
pub const ALBUM: &str = "CPLAlbum";
pub const INSIDE: &str = "CPLContainerRelation";
/// Between the two that a relation is about, in its name.
const IN: &str = "-IN-";

const VIDEOS: [&str; 7] = [
    "com.apple.quicktime-movie",
    "com.apple.m4v-video",
    "public.mpeg-4",
    "public.mpeg",
    "public.avi",
    "public.3gpp",
    "public.3gpp2",
];
/// An album, and not a folder of albums or something that Photos keeps for itself.
const OF_THE_USER: i64 = 0;
/// Frames of a burst that the user has kept, or that stand for it.
const KEPT: i64 = 8 | 16;

/// One of them, by its name.
#[derive(Debug, PartialEq)]
pub enum Record {
    Master(String, Master),
    Asset(String, Asset),
    /// What the user calls it.
    Album(String, String),
    Inside {
        photo: String,
        album: String,
    },
    Outside {
        photo: String,
        album: String,
    },
    /// Whatever it was. Also what Apple's own apps don't show: copies that were merged
    /// with another one, and the frames of a burst that nobody picked.
    Gone(String),
}

/// The file that was uploaded.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Master {
    pub name: String,
    pub size: u64,
    pub is_video: bool,
    pub width: u32,
    pub height: u32,
    /// There's a clip with it.
    pub moves: bool,
}

/// What the library says about it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub master: String,
    /// By the clock where it was taken, in milliseconds since 1970.
    pub taken: Option<i64>,
    pub added: Option<i64>,
    pub seconds: Option<f64>,
    pub position: Option<(f64, f64)>,
    pub favorite: bool,
    pub hidden: bool,
    pub trashed: bool,
    /// How large it is with the user's changes. Zero if there are none.
    pub width: u32,
    pub height: u32,
}

/// What a field of a record says.
fn field<'a>(record: &'a Value, name: &str) -> &'a Value {
    &record["fields"][name]["value"]
}

fn number(record: &Value, name: &str) -> Option<i64> {
    let value = field(record, name);
    value
        .as_i64()
        .or_else(|| Some(value.as_f64()?.round() as i64))
}

fn is_on(record: &Value, name: &str) -> bool {
    number(record, name) == Some(1)
}

fn length(record: &Value, name: &str) -> u32 {
    let number = number(record, name);
    number.and_then(|n| n.try_into().ok()).unwrap_or(0)
}

/// Width and height of one of the sizes, or zeros.
fn extent(record: &Value, size: &str) -> (u32, u32) {
    let side = |side: &str| length(record, &format!("{size}{side}"));
    (side("Width"), side("Height"))
}

/// A text, which most records have in Base64.
fn text(record: &Value, name: &str) -> Option<String> {
    let value = field(record, name).as_str()?;
    let plain = record["fields"][name]["type"] == "STRING";
    let decoded = (!plain)
        .then(|| BASE64_STANDARD.decode(value).ok())
        .flatten();
    let decoded = decoded.and_then(|bytes| String::from_utf8(bytes).ok());
    tidy(&decoded.unwrap_or_else(|| value.to_owned()))
}

/// The record that this one points to.
fn points_to(record: &Value, name: &str) -> Option<String> {
    Some(field(record, name)["recordName"].as_str()?.to_owned())
}

pub fn read(record: &Value) -> Option<Record> {
    let name = record["recordName"].as_str()?.to_owned();
    let is_gone = record["deleted"] == true || is_on(record, "isExpunged");
    if let Some((photo, album)) = name.split_once(IN) {
        let (photo, album) = (photo.to_owned(), album.to_owned());
        return Some(match is_gone || is_on(record, "isDeleted") {
            true => Record::Outside { photo, album },
            false => Record::Inside { photo, album },
        });
    }
    if is_gone {
        return Some(Record::Gone(name));
    }
    match record["recordType"].as_str()? {
        MASTER => Some(Record::Master(name, master(record))),
        ASSET => Some(match asset(record) {
            Some(asset) => Record::Asset(name, asset),
            None => Record::Gone(name),
        }),
        ALBUM => {
            let of_the_user = number(record, "albumType") == Some(OF_THE_USER)
                && !is_on(record, "isDeleted")
                && !name.starts_with("----");
            let title = text(record, "albumNameEnc").or_else(|| text(record, "albumName"));
            Some(match title.filter(|_| of_the_user) {
                Some(title) => Record::Album(name, title),
                None => Record::Gone(name),
            })
        }
        _ => None,
    }
}

/// The name of the record that puts a photo in an album.
pub fn inside(photo: &str, album: &str) -> String {
    format!("{photo}{IN}{album}")
}

fn master(record: &Value) -> Master {
    let kind = field(record, "itemType").as_str().unwrap_or_default();
    let name = text(record, "filenameEnc");
    let (mut width, mut height) = extent(record, "resOriginal");
    // iCloud's own pictures are upright, whatever the camera's are.
    let (across, down) = extent(record, "resJPEGThumb");
    let is_turned = match across > 0 && down > 0 && across != down {
        true => (width > height) != (across > down) && width != height,
        false => number(record, "originalOrientation").is_some_and(|o| (5..=8).contains(&o)),
    };
    if is_turned {
        std::mem::swap(&mut width, &mut height);
    }
    Master {
        name: name.unwrap_or_else(|| format!("photo.{}", ending(kind))),
        size: field(record, "resOriginalRes")["size"]
            .as_u64()
            .unwrap_or(0),
        is_video: VIDEOS.contains(&kind),
        width,
        height,
        moves: field(record, "resOriginalVidComplFileType").is_string(),
    }
}

/// What the name of such a file ends with.
fn ending(kind: &str) -> &'static str {
    match kind {
        "public.heic" => "heic",
        "public.heif" => "heif",
        "public.png" => "png",
        "public.avif" => "avif",
        "org.webmproject.webp" => "webp",
        "com.compuserve.gif" => "gif",
        "public.tiff" => "tiff",
        "com.adobe.raw-image" => "dng",
        "com.apple.quicktime-movie" => "mov",
        "com.apple.m4v-video" => "m4v",
        "public.mpeg-4" => "mp4",
        _ => "jpg",
    }
}

fn asset(record: &Value) -> Option<Asset> {
    let master = points_to(record, "masterRef")?;
    let flags = number(record, "burstFlags").unwrap_or(0);
    let is_left_out = flags != 0 && flags & KEPT == 0;
    if is_left_out || points_to(record, "remappedRef").is_some() {
        return None;
    }
    let zone = number(record, "timeZoneOffset").unwrap_or(0) * 1000;
    let (width, height) = extent(record, "resJPEGFull");
    Some(Asset {
        master,
        taken: number(record, "assetDate").map(|at| at.saturating_add(zone)),
        added: number(record, "addedDate"),
        seconds: field(record, "duration").as_f64(),
        position: position(record),
        favorite: is_on(record, "isFavorite"),
        hidden: is_on(record, "isHidden"),
        trashed: is_on(record, "isDeleted"),
        width,
        height,
    })
}

/// A small property list, or two numbers.
#[derive(Deserialize)]
struct Place {
    lat: Option<f64>,
    lon: Option<f64>,
}

fn position(record: &Value) -> Option<(f64, f64)> {
    let listed = ["locationEnc", "locationV2Enc"].iter().find_map(|name| {
        let list = BASE64_STANDARD.decode(field(record, name).as_str()?).ok()?;
        let place: Place = plist::from_bytes(&list).ok()?;
        place.lat.zip(place.lon)
    });
    let plain = |name| field(record, name).as_f64();
    let plain = || plain("locationLatitude").zip(plain("locationLongitude"));
    let (latitude, longitude) = listed.or_else(plain)?;
    // Those who don't know write zeros, or a place that there isn't.
    let known = latitude.abs() <= 90.0 && longitude.abs() <= 180.0;
    (known && (latitude, longitude) != (0.0, 0.0)).then_some((latitude, longitude))
}

/// The two of them together.
pub fn item(id: &str, asset: &Asset, master: &Master) -> Item {
    let edited = asset.width > 0 && asset.height > 0;
    let (width, height) = match edited {
        true => (asset.width, asset.height),
        false => (master.width, master.height),
    };
    Item {
        id: id.to_owned(),
        name: master.name.clone(),
        size: master.size,
        taken: asset.taken,
        uploaded: asset.added,
        width,
        height,
        seconds: master.is_video.then(|| asset.seconds.unwrap_or(0.0)),
        position: asset.position,
        favorite: asset.favorite,
        hidden: asset.hidden,
        trashed: asset.trashed,
        ..Item::default()
    }
}

/// Something that can be fetched without a sign-in, for a while. It's a secret.
#[derive(Clone)]
pub struct Link {
    pub address: String,
    pub size: u64,
}

fn link(record: &Value, name: &str) -> Option<Link> {
    let value = field(record, name);
    Some(Link {
        address: value["downloadURL"].as_str()?.to_owned(),
        size: value["size"].as_u64().unwrap_or(0),
    })
}

/// Everything there is of one photo.
#[derive(Clone)]
pub struct Links {
    /// JPEGs with the user's changes, the smallest first, by their longest side.
    pictures: Vec<(u32, Link)>,
    /// None if it's a video, or if it's not what the user has made of it.
    still: Option<(u32, Link)>,
    pub original: Option<Link>,
    pub clip: Option<Link>,
    pub until: Instant,
}

impl Links {
    pub fn new(asset: &Value, master: &Value, life: Duration) -> Self {
        let mut pictures = Vec::new();
        for size in ["resJPEGThumb", "resJPEGMed", "resJPEGLarge", "resJPEGFull"] {
            let name = format!("{size}Res");
            let found = [asset, master].iter().find_map(|record| {
                let (width, height) = extent(record, size);
                Some((width.max(height), link(record, &name)?))
            });
            pictures.extend(found);
        }
        pictures.sort_by_key(|(longest, _)| *longest);
        let original = link(master, "resOriginalRes");
        let kind = field(master, "itemType").as_str().unwrap_or_default();
        let is_edited = link(asset, "resJPEGFullRes").is_some();
        let is_still = !VIDEOS.contains(&kind) && !is_edited;
        let (width, height) = extent(master, "resOriginal");
        let still = original.clone().filter(|_| is_still);
        Self {
            pictures,
            still: still.map(|link| (width.max(height), link)),
            original,
            clip: link(master, "resOriginalVidComplRes"),
            until: Instant::now() + life,
        }
    }

    /// The smallest picture with so many pixels on its longest side, or else the
    /// largest. The original only counts if `every` pixel matters, or if there's
    /// nothing else.
    pub fn picture(&self, longest: u32, every: bool) -> Option<&Link> {
        let ready = self.pictures.iter().find(|(side, _)| *side >= longest);
        let largest = self.pictures.last();
        let found = match every {
            true => ready.or_else(|| {
                let sides = [largest, self.still.as_ref()];
                sides.into_iter().flatten().max_by_key(|(side, _)| *side)
            }),
            false => ready.or(largest).or(self.still.as_ref()),
        };
        found.map(|(_, link)| link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A record with these fields.
    fn record(kind: &str, name: &str, fields: Value) -> Value {
        let fields = fields.as_object().unwrap().iter();
        let fields = fields.map(|(name, value)| (name.clone(), json!({"value": value})));
        let fields: serde_json::Map<_, _> = fields.collect();
        json!({"recordType": kind, "recordName": name, "fields": fields})
    }

    fn encoded(text: &str) -> String {
        BASE64_STANDARD.encode(text)
    }

    #[test]
    fn a_photo_is_an_asset_with_its_master() {
        let mut place = Vec::new();
        let list = plist::Dictionary::from_iter([("lat", 52.5), ("lon", -13.25)]);
        plist::to_writer_binary(&mut place, &list).unwrap();
        let master = json!({"filenameEnc": encoded("IMG_1.HEIC"), "itemType": "public.heic",
            "resOriginalRes": {"size": 7, "downloadURL": "https://secret"},
            "resOriginalWidth": 4032, "resOriginalHeight": 3024, "originalOrientation": 6,
            "resOriginalVidComplFileType": "com.apple.quicktime-movie"});
        let Some(Record::Master(name, master)) = read(&record(MASTER, "M", master)) else {
            panic!("no master");
        };
        assert_eq!((&*name, master.width, master.height), ("M", 3024, 4032));
        assert!(master.moves && !master.is_video);
        let fields = json!({"masterRef": {"recordName": "M"}, "assetDate": 1_700_000_000_000i64,
            "addedDate": 1_700_000_100_000i64, "timeZoneOffset": 3600, "isFavorite": 1,
            "isHidden": 0, "duration": 0, "locationEnc": BASE64_STANDARD.encode(&place)});
        let Some(Record::Asset(name, asset)) = read(&record(ASSET, "A", fields)) else {
            panic!("no asset");
        };
        let item = item(&name, &asset, &master);
        let expected = Item {
            id: "A".into(),
            name: "IMG_1.HEIC".into(),
            size: 7,
            taken: Some(1_700_003_600_000),
            uploaded: Some(1_700_000_100_000),
            width: 3024,
            height: 4032,
            position: Some((52.5, -13.25)),
            favorite: true,
            ..Item::default()
        };
        assert_eq!(item, expected);
        // Nothing that's kept has a link in it.
        assert!(!serde_json::to_string(&master).unwrap().contains("secret"));
    }

    #[test]
    fn what_the_users_apps_leave_out_isnt_there() {
        let photo = |more: Value| {
            let mut fields = json!({"masterRef": {"recordName": "M"}});
            let more = more.as_object().unwrap().clone();
            fields.as_object_mut().unwrap().extend(more);
            match read(&record(ASSET, "A", fields)) {
                Some(Record::Asset(_, asset)) => format!("{}{}", asset.hidden, asset.trashed),
                Some(Record::Gone(name)) => name,
                other => format!("{other:?}"),
            }
        };
        assert_eq!(photo(json!({"isHidden": 1})), "truefalse");
        assert_eq!(photo(json!({"isDeleted": 1})), "falsetrue");
        assert_eq!(photo(json!({"isExpunged": 1})), "A");
        assert_eq!(photo(json!({"remappedRef": {"recordName": "B"}})), "A");
        assert_eq!(photo(json!({"burstId": "x", "burstFlags": 2})), "A");
        for flags in [0, 8, 10, 16, 52] {
            assert_eq!(photo(json!({"burstFlags": flags})), "falsefalse", "{flags}");
        }
        // Not without a file, and not what's deleted for good.
        assert_eq!(
            read(&record(ASSET, "A", json!({}))),
            Some(Record::Gone("A".into()))
        );
        let purged = json!({"recordName": "A", "recordType": null, "deleted": true});
        assert_eq!(read(&purged), Some(Record::Gone("A".into())));
        assert_eq!(read(&record("CPLFaceCrop", "F", json!({}))), None);
    }

    #[test]
    fn albums_are_what_the_user_put_together() {
        let album = |name: &str, kind: i64, deleted: i64| {
            let title = encoded("Sea 🌊");
            let fields = json!({"albumNameEnc": title, "albumType": kind, "isDeleted": deleted});
            read(&record(ALBUM, name, fields)).unwrap()
        };
        let gone = |name: &str| Record::Gone(name.into());
        assert_eq!(album("X", 0, 0), Record::Album("X".into(), "Sea 🌊".into()));
        assert_eq!(album("X", 3, 0), gone("X"));
        assert_eq!(album("X", 0, 1), gone("X"));
        assert_eq!(
            album("----Root-Folder----", 0, 0),
            gone("----Root-Folder----")
        );
        let (photo, album) = ("A".to_owned(), "X".to_owned());
        let inside = inside(&photo, &album);
        assert_eq!(
            read(&record(INSIDE, &inside, json!({}))),
            Some(Record::Inside {
                photo: photo.clone(),
                album: album.clone()
            })
        );
        let purged = json!({"recordName": inside, "recordType": null, "deleted": true});
        assert_eq!(read(&purged), Some(Record::Outside { photo, album }));
    }

    #[test]
    fn the_smallest_picture_that_will_do_is_enough() {
        let sized = |name: &str, width: u32| {
            [
                (
                    format!("{name}Res"),
                    json!({"downloadURL": format!("{name}/{width}"), "size": 1}),
                ),
                (format!("{name}Width"), json!(width)),
                (format!("{name}Height"), json!(width / 2)),
            ]
        };
        let mut fields: serde_json::Map<_, _> = [
            sized("resJPEGThumb", 480),
            sized("resJPEGMed", 2048),
            sized("resOriginal", 4032),
        ]
        .into_iter()
        .flatten()
        .collect();
        fields.insert("itemType".into(), json!("public.heic"));
        let master = record(MASTER, "M", Value::Object(fields.clone()));
        let asset = record(ASSET, "A", json!({}));
        let get = |asset: &Value, master: &Value, longest, every| {
            let links = Links::new(asset, master, Duration::ZERO);
            let link = links.picture(longest, every);
            link.map_or(String::new(), |link| link.address.clone())
        };
        assert_eq!(get(&asset, &master, 300, false), "resJPEGThumb/480");
        assert_eq!(get(&asset, &master, 1440, false), "resJPEGMed/2048");
        assert_eq!(get(&asset, &master, 2880, false), "resJPEGMed/2048");
        assert_eq!(get(&asset, &master, 4032, true), "resOriginal/4032");
        // With the user's changes, and never without them.
        let fields = [sized("resJPEGThumb", 481), sized("resJPEGFull", 3000)];
        let fields = fields.into_iter().flatten().collect();
        let edited = record(ASSET, "A", Value::Object(fields));
        assert_eq!(get(&edited, &master, 300, false), "resJPEGThumb/481");
        assert_eq!(get(&edited, &master, 4032, true), "resJPEGFull/3000");
        // The original of a video isn't a picture.
        let mut video = master.clone();
        video["fields"]["itemType"]["value"] = json!("public.mpeg-4");
        assert_eq!(get(&asset, &video, 4032, true), "resJPEGMed/2048");
        assert_eq!(get(&asset, &record(MASTER, "M", json!({})), 1, true), "");
    }
}
