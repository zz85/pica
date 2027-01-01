//! What Amazon Photos says about a photo, in our words.

use crate::{About, Album, Digest, Item, Kind, camera, iso_6709, tidy};
use jiff::civil::DateTime;
use serde_json::Value;

/// Percent. Below this, things are often wrong.
const SURE: f64 = 60.0;

/// What we ask for when we search.
pub const SEEN: &str = "type:(PHOTOS OR VIDEOS)";

/// A photo or a video, if that's what a node is.
pub fn photo(node: &Value) -> Option<Item> {
    let content = &node["contentProperties"];
    let (kind, _) = content["contentType"].as_str()?.split_once('/')?;
    if node["kind"] != "FILE" || !["image", "video"].contains(&kind) {
        return None;
    }
    let about = &content[kind];
    let text = |name| tidy(about[name].as_str()?);
    let value = |name| {
        let v = &about[name];
        v.as_f64().or_else(|| fraction(v.as_str()?))
    };
    let positive = |name| value(name).filter(|n| *n > 0.0);
    let pixels = |name| positive(name).unwrap_or(0.0) as u32;
    let name = node["name"].as_str().and_then(tidy);
    let settings = &node["settings"];
    Some(Item {
        id: node["id"].as_str()?.to_owned(),
        name: name.unwrap_or_else(|| "Untitled".into()),
        size: content["size"].as_u64()?,
        digest: content["md5"].as_str().and_then(from_hex).map(Digest::Md5),
        // They write local time, and say it's UTC.
        taken: content["contentDate"].as_str().and_then(millis),
        uploaded: node["createdDate"].as_str().and_then(millis),
        // How a video has to be turned stands there, too, but this is its size after that.
        width: pixels("width"),
        height: pixels("height"),
        seconds: (kind == "video").then(|| positive("duration").unwrap_or(0.0)),
        camera: camera(text("make"), text("model")),
        lens: text("lensModel"),
        exposure: positive("exposureTime"),
        aperture: positive("fNumber").or_else(|| value("apertureValue").map(from_apex)),
        iso: ["isoSpeedRatings", "photographicSensitivity", "isoSpeed"]
            .iter()
            .find_map(|name| positive(name))
            .map(|n| n as u32),
        focal_length: positive("focalLength"),
        position: text("location").and_then(|t| iso_6709(&t)),
        favorite: settings["favorite"] == true,
        hidden: settings["hidden"] == true,
        trashed: node["status"] == "TRASH",
        reduced: false,
    })
}

/// Whether a photo has a clip, which is a node of its own.
pub fn moves(node: &Value) -> bool {
    let assets = node["childAssetTypeInfo"].as_array();
    let mut assets = assets.into_iter().flatten();
    assets.any(|asset| asset["assetType"] == "LIVE_VIDEO")
}

/// The clip of a Live Photo, if that's what a node is: its ID, how its name
/// ends, and what it has to be.
pub fn clip(node: &Value) -> Option<(&str, String, Option<Digest>, Option<u64>)> {
    (node["assetProperties"]["assetType"] == "LIVE_VIDEO").then_some(())?;
    let content = &node["contentProperties"];
    let end = node["name"].as_str().and_then(|name| name.rsplit_once('.'));
    let end = end.map(|(_, end)| end.to_lowercase());
    let end = end.filter(|end| ["mov", "mp4"].contains(&&**end));
    Some((
        node["id"].as_str()?,
        end.unwrap_or_else(|| "mov".into()),
        content["md5"].as_str().and_then(from_hex).map(Digest::Md5),
        content["size"].as_u64(),
    ))
}

/// An album, if that's what a node is.
pub fn album(node: &Value) -> Option<Album> {
    (node["kind"] == "VISUAL_COLLECTION").then_some(())?;
    let name = node["name"].as_str().and_then(tidy);
    Some(Album {
        kind: Kind::Album,
        id: node["id"].as_str()?.to_owned(),
        name: name.unwrap_or_else(|| "Untitled album".into()),
        photos: 0,
    })
}

/// What a node is in: albums, but also folders.
pub fn parents(node: &Value) -> impl Iterator<Item = &str> {
    let groups = node["parentMap"].as_object();
    let groups = groups.into_iter().flat_map(|map| map.values());
    let lists = groups.chain([&node["parents"]]);
    lists
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
}

/// People, places and things that a search has counted.
pub fn groups(found: &Value) -> Vec<Album> {
    let shelf = |kind, facet: &str, label: &'static str, value: &'static str| {
        let list = found["aggregations"][facet].as_array();
        let list = list.into_iter().flatten().filter_map(move |entry| {
            let text = |path: &str| entry.pointer(path)?.as_str().and_then(tidy);
            let id = text(value)?;
            // These become part of a question, so they mustn't change what it says.
            if id.contains(['(', ')', '"', '\\', ' ']) {
                return None;
            }
            Some(Album {
                kind,
                id,
                name: text(label)?,
                photos: entry["count"].as_u64()? as u32,
            })
        });
        list.collect::<Vec<_>>()
    };
    [
        // "people" has those with names. The others are only numbers.
        shelf(Kind::Person, "people", "/searchData/clusterName", "/match"),
        shelf(Kind::Place, "location", "/match", "/searchData/locationId"),
        shelf(Kind::Thing, "things", "/match", "/match"),
    ]
    .concat()
}

/// What Amazon recognized in a photo.
pub fn about(found: &Value) -> About {
    let place = &found["location"];
    let mut parts: Vec<String> = Vec::new();
    for names in [
        &["city", "district", "county"][..],
        &["state"],
        &["country"],
    ] {
        let name = names.iter().find_map(|name| tidy(place[*name].as_str()?));
        parts.extend(name.filter(|name| !parts.contains(name)));
    }
    let people = found["faceClusters"]["clusterNames"].as_array();
    let people = people.into_iter().flatten();
    let things = found["conceptsWithConfidence"]["matches"].as_array();
    let things = things.into_iter().flatten().filter_map(|thing| {
        let sure = thing["confidence"].as_f64().filter(|sure| *sure >= SURE)?;
        Some((sure, tidy(&thing["concept"].as_str()?.replace('_', " "))?))
    });
    let mut things: Vec<(f64, String)> = things.collect();
    things.sort_by(|a, b| b.0.total_cmp(&a.0));
    About {
        people: people.filter_map(|name| tidy(name.as_str()?)).collect(),
        place: (!parts.is_empty()).then(|| parts.join(", ")),
        things: things.into_iter().map(|(_, name)| name).take(12).collect(),
    }
}

/// How to ask for the photos in one of those.
pub fn filter(kind: Kind, id: &str) -> Option<String> {
    let field = match kind {
        Kind::Album => return None,
        Kind::Person => "people",
        Kind::Place => "location",
        Kind::Thing => "things",
    };
    Some(format!("{SEEN} AND {field}:({id})"))
}

fn from_hex(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// "2024-05-01T10:00:00.123Z", as if it were UTC.
fn millis(text: &str) -> Option<i64> {
    let at: DateTime = text.trim_end_matches('Z').parse().ok()?;
    let at = at.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?;
    // A camera that doesn't know says it's the year 0.
    (at.year() > 1800).then(|| at.timestamp().as_millisecond())
}

/// "1/60" or "2.8".
fn fraction(text: &str) -> Option<f64> {
    let number = match text.split_once('/') {
        Some((a, b)) => a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?,
        None => text.trim().parse().ok()?,
    };
    Some(number).filter(|n| n.is_finite())
}

/// EXIF can store the aperture as a power of the square root of two.
fn from_apex(value: f64) -> f64 {
    2f64.powf(value / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_photo_is_described() {
        let node = json!({"id": "a", "kind": "FILE", "name": "IMG_1.HEIC",
            "createdDate": "2025-07-13T01:00:00.000Z", "settings": {"favorite": true},
            "parents": ["folder"], "parentMap": {"VISUAL_COLLECTION": ["trip"]},
            "contentProperties": {"contentType": "image/heic", "size": 1234,
                "md5": "0123456789abcdef0123456789ABCDEF",
                "contentDate": "2025-07-12T14:03:22.500Z",
                "image": {"width": 3024, "height": "4032", "make": "Apple",
                    "model": "iPhone 16 Pro", "exposureTime": "1/60",
                    "apertureValue": "54823/32325", "focalLength": "157/100",
                    "isoSpeedRatings": "80", "location": "+37.800000-122.400000"}}});
        let photo = photo(&node).unwrap();
        assert_eq!((photo.width, photo.height, photo.size), (3024, 4032, 1234));
        let taken = "2025-07-12T14:03:22.500Z"
            .parse::<jiff::Timestamp>()
            .unwrap();
        assert_eq!(photo.taken, Some(taken.as_millisecond()));
        assert_eq!(photo.camera.as_deref(), Some("Apple iPhone 16 Pro"));
        assert!((photo.aperture.unwrap() - 1.8).abs() < 0.01);
        assert_eq!(photo.exposure, Some(1.0 / 60.0));
        assert_eq!(
            (photo.iso, photo.position),
            (Some(80), Some((37.8, -122.4)))
        );
        assert!(photo.favorite && !photo.hidden && photo.uploaded.is_some());
        let Some(Digest::Md5(sum)) = photo.digest else {
            panic!()
        };
        assert_eq!(sum[..3], [0x01, 0x23, 0x45]);
        assert_eq!(parents(&node).collect::<Vec<_>>(), ["trip", "folder"]);
    }

    #[test]
    fn a_video_is_described() {
        let with = |video: Value| {
            let node = json!({"id": "v", "kind": "FILE", "name": "IMG_2.MOV",
                "contentProperties": {"contentType": "video/quicktime", "size": 99,
                    "contentDate": "2025-07-12T14:03:22.500Z", "video": video}});
            photo(&node).unwrap()
        };
        let video = with(json!({"width": 1080, "height": 1920, "rotate": 90,
            "duration": 63.33867, "make": "Apple", "model": "iPhone 16 Pro",
            "location": "-33.8000+151.2000+012.3/"}));
        assert_eq!((video.width, video.height), (1080, 1920));
        assert_eq!(video.seconds, Some(63.33867));
        assert_eq!(video.position, Some((-33.8, 151.2)));
        assert_eq!(video.camera.as_deref(), Some("Apple iPhone 16 Pro"));
        // It's a video all the same.
        let vague = with(json!({"width": 640, "height": "480"}));
        assert_eq!((vague.width, vague.height), (640, 480));
        assert_eq!(vague.seconds, Some(0.0));
    }

    #[test]
    fn nonsense_from_cameras_is_left_out() {
        let with = |image: Value| {
            let node = json!({"id": "a", "kind": "FILE", "contentProperties":
                {"contentType": "image/jpeg", "size": 1, "md5": "nonsense",
                "contentDate": "0000-00-00T00:00:00Z", "image": image}});
            photo(&node).unwrap()
        };
        let empty = with(json!({}));
        assert_eq!((empty.name.as_str(), empty.digest), ("Untitled", None));
        let odd = with(json!({"make": "NIKON CORPORATION", "model": "NIKON D90",
            "exposureTime": "0/0", "apertureValue": "inf", "width": "x", "lensModel": "\u{0}\n ",
            "location": "+0.0+0.0"}));
        assert_eq!(odd.camera.as_deref(), Some("NIKON D90"));
        let plain = Item {
            camera: None,
            ..odd
        };
        assert_eq!(plain, empty);
        for other in [
            json!({"id": "v", "kind": "FILE",
                "contentProperties": {"contentType": "audio/mp4", "size": 1}}),
            json!({"id": "c", "kind": "ASSET",
                "contentProperties": {"contentType": "image/jpeg", "size": 1}}),
            json!({"id": "f", "kind": "FOLDER"}),
        ] {
            assert_eq!(photo(&other), None);
        }
    }

    #[test]
    fn what_is_in_a_photo_is_told() {
        let found = json!({
            "location": {"city": "Springfield", "state": "Ohio", "country": "United States"},
            "faceClusters": {"clusterNames": ["Robin", ""]},
            "conceptsWithConfidence": {"matches": [
                {"concept": "sail_boat", "confidence": 71.5},
                {"concept": "lake", "confidence": 98.0},
                {"concept": "whale", "confidence": 12.0},
            ]},
        });
        let about = about(&found);
        assert_eq!(about.place.unwrap(), "Springfield, Ohio, United States");
        assert_eq!(about.people, ["Robin"]);
        assert_eq!(about.things, ["lake", "sail boat"]);
        let same = json!({"location": {"state": "Singapore", "country": "Singapore"}});
        assert_eq!(super::about(&same).place.unwrap(), "Singapore");
        assert_eq!(super::about(&json!({})), About::default());
    }

    #[test]
    fn people_places_and_things_are_listed() {
        let found = json!({"aggregations": {
            "people": [{"match": "c1", "count": 12, "searchData": {"clusterName": "Ada"}},
                {"match": "c2", "count": 3, "searchData": {"clusterName": ""}}],
            "location": [{"match": "Lisbon, Portugal", "count": 9,
                "searchData": {"locationId": "l-1"}}],
            "things": [{"match": "beach", "count": 5}, {"match": "x) OR (y", "count": 5}]}});
        let groups = groups(&found);
        let all: Vec<_> = groups
            .iter()
            .map(|g| (g.kind, &*g.id, &*g.name, g.photos))
            .collect();
        assert_eq!(
            all,
            [
                (Kind::Person, "c1", "Ada", 12),
                (Kind::Place, "l-1", "Lisbon, Portugal", 9),
                (Kind::Thing, "beach", "beach", 5)
            ]
        );
        let question = filter(Kind::Place, "l-1");
        assert_eq!(
            question.as_deref(),
            Some("type:(PHOTOS OR VIDEOS) AND location:(l-1)")
        );
    }
}
