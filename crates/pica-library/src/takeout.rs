//! Reads what Google Takeout says about the photos in a folder.
//!
//! Google lets no other program see somebody's photos, but it hands out all of
//! them in one go. Next to each photo is a JSON file with what Google Photos knows
//! about it. Such photos have a copy there, so they get one here, too: in a cloud
//! library that can be looked through like the others, but not connected to.

use crate::{
    catalog::{Source, Stamp},
    dates::Origin,
    library::{Progress, Shared},
    volumes,
};
use anyhow::{Context, Result};
use jiff::{Timestamp, tz::TimeZone};
use pica_cloud::{Item, Kind};
use rayon::prelude::*;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

/// The service and its name.
const GOOGLE: (&str, &str) = ("google", "Google Photos");
/// Notes are small, so anything larger is something else.
pub const LARGEST: u64 = 1 << 20;
/// Added to a photo's name since 2024, or as much of it as there's room for.
const ENDING: &str = "supplemental-metadata";
/// Names of notes are cut off after 46 characters.
const SHORTENED: usize = 40;
const BATCH: usize = 4096;

/// What a JSON file says about a photo, or about an album.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Note {
    title: String,
    url: String,
    /// Only photos have this.
    photo_taken_time: Option<Time>,
    /// When it got to Google Photos.
    creation_time: Option<Time>,
    geo_data: Place,
    people: Vec<Person>,
    favorited: bool,
    archived: bool,
    trashed: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Time {
    /// Seconds since 1970, UTC.
    timestamp: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Place {
    latitude: f64,
    longitude: f64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Person {
    name: String,
}

impl Time {
    fn millis(&self) -> Option<i64> {
        self.timestamp.parse::<i64>().ok()?.checked_mul(1000)
    }
}

impl Note {
    /// What Google Photos calls it.
    fn node(&self) -> String {
        let id = self.url.split_once("photos.google.com/");
        let id = id.and_then(|(_, path)| path.trim_end_matches('/').rsplit('/').next());
        match id.filter(|id| !id.is_empty()) {
            Some(id) => id.to_owned(),
            None => {
                let taken = self.photo_taken_time.as_ref().map(|t| &*t.timestamp);
                format!("{} {}", self.title, taken.unwrap_or_default())
            }
        }
    }

    fn position(&self) -> Option<(f64, f64)> {
        let Place {
            latitude,
            longitude,
        } = self.geo_data;
        // In the middle of the sea is what it says when it doesn't know.
        (latitude != 0.0 || longitude != 0.0).then_some((latitude, longitude))
    }

    /// When it was taken by the clock there. The time zone is a guess.
    fn taken(&self) -> Option<i64> {
        let utc = self.photo_taken_time.as_ref()?.millis()?;
        let at = Timestamp::from_millisecond(utc).ok()?;
        let home = TimeZone::system().to_offset(at).seconds() as i64;
        let offset = match self.position() {
            // Summer time and borders make more of a difference than this.
            Some((_, longitude)) if (longitude * 240.0 - home as f64).abs() > 7200.0 => {
                (longitude / 15.0).round() as i64 * 3600
            }
            _ => home,
        };
        Some(utc + offset * 1000)
    }
}

/// What to tell apart two folders by. Large exports come in several archives, and
/// a photo can be in another one than its note.
fn export_folder(path: &str) -> &str {
    let mut rest = path;
    let mut found = path;
    while !rest.is_empty() {
        let (name, below) = rest.split_once('/').unwrap_or((rest, ""));
        let is_top = name
            .get(..7)
            .is_some_and(|n| n.eq_ignore_ascii_case("takeout"));
        rest = below;
        if is_top {
            found = below;
        }
    }
    found
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Splits "IMG(2)" into "IMG" and "(2)".
fn number(name: &str) -> (&str, &str) {
    let digits = |inside: &str| !inside.is_empty() && inside.bytes().all(|b| b.is_ascii_digit());
    match name.rfind('(') {
        Some(at) if name[at + 1..].strip_suffix(')').is_some_and(digits) => name.split_at(at),
        _ => (name, ""),
    }
}

/// Which notes there are: their folders, the names of the photos they're about,
/// as far as that fits, and the numbers of photos with the same name.
#[derive(Default)]
struct Names<'a> {
    notes: HashMap<(&'a str, &'a str, &'a str), usize>,
}

impl<'a> Names<'a> {
    fn add(&mut self, folder: &'a str, name: &'a str, note: usize) {
        let name = name.strip_suffix(".json").unwrap_or(name);
        let (name, number) = number(name);
        let name = match name.rsplit_once('.') {
            Some((photo, ending)) if ENDING.starts_with(ending) => photo,
            _ => name,
        };
        self.notes.insert((folder, name, number), note);
    }

    /// The note for a photo, and whether that's about what it was before it was
    /// edited.
    fn find(&self, folder: &str, name: &str) -> Option<(usize, bool)> {
        // It may have been called that all along.
        if let Some(note) = self.about(folder, name, "") {
            return Some((note, false));
        }
        let (stem, extension) = name.rsplit_once('.')?;
        let (stem, number) = number(stem);
        if let Some(note) = self.about(folder, &format!("{stem}.{extension}"), number) {
            return Some((note, false));
        }
        // "-edited", in the user's language.
        let (stem, word) = stem.rsplit_once('-')?;
        let is_word = !word.is_empty() && word.chars().all(char::is_alphabetic);
        let note = is_word.then(|| self.about(folder, &format!("{stem}.{extension}"), number))?;
        Some((note?, true))
    }

    fn about(&self, folder: &str, name: &str, number: &str) -> Option<usize> {
        let shorter = name.char_indices().skip(SHORTENED).map(|(at, _)| at);
        let mut lengths: Vec<usize> = shorter.collect();
        lengths.push(name.len());
        let mut lengths = lengths.into_iter().rev();
        lengths.find_map(|end| self.notes.get(&(folder, &name[..end], number)).copied())
    }
}

/// A photo in Google Photos.
struct Found {
    item: Item,
    taken: Option<i64>,
}

/// Reads the notes in a folder, if there are any and something has changed.
pub fn read(
    shared: &Shared,
    source: &Source,
    mount: &Path,
    photos: &[(String, Stamp)],
    notes: &[(String, Stamp)],
) -> Result<()> {
    // Most JSON files are about something else.
    let with_photos: HashSet<&str> = photos
        .iter()
        .map(|p| export_folder(split(&p.0).0))
        .collect();
    let folder = |path| export_folder(split(path).0);
    let notes: Vec<_> = notes
        .iter()
        .filter(|n| with_photos.contains(folder(&n.0)))
        .collect();
    if notes.is_empty() {
        return Ok(());
    }
    let mut hash = blake3::Hasher::new();
    let with_notes: HashSet<&str> = notes.iter().map(|n| folder(&n.0)).collect();
    let own = photos.iter().filter(|p| with_notes.contains(folder(&p.0)));
    for file in notes.iter().copied().chain(own) {
        hash.update(format!("{file:?}").as_bytes());
    }
    let hash = hash.finalize().to_string();
    let setting = setting(source.id);
    if shared.catalog.lock().unwrap().setting(&setting)?.as_ref() == Some(&hash) {
        return Ok(());
    }
    shared.status.lock().unwrap().scan = Some(Progress {
        name: GOOGLE.1.into(),
        done: 0,
        total: photos.len() as u32,
        failed: 0,
    });
    (shared.changed)();

    let read = |file: &&(String, Stamp)| -> Option<Note> {
        serde_json::from_slice(&std::fs::read(volumes::place(mount, &file.0)).ok()?).ok()
    };
    let said: Vec<Option<Note>> = notes.par_iter().map(read).collect();
    let mut names = Names::default();
    let mut albums: HashMap<&str, &str> = HashMap::new();
    for (at, (file, note)) in notes.iter().zip(&said).enumerate() {
        let Some(note) = note else { continue };
        let folder = folder(&file.0);
        if note.photo_taken_time.is_some() {
            names.add(folder, split(&file.0).1, at);
        } else if !note.title.is_empty() {
            albums.insert(folder, &note.title);
        }
    }

    let mut found: BTreeMap<u32, Found> = BTreeMap::new();
    let mut groups: BTreeMap<(Kind, &str), Vec<String>> = BTreeMap::new();
    let mut catalog = shared.catalog.lock().unwrap();
    for (path, stamp) in photos {
        let (folder, name) = (folder(path), split(path).1);
        let Some((at, edited)) = names.find(folder, name) else {
            continue;
        };
        let note = said[at].as_ref().filter(|note| !note.trashed);
        let photo = catalog.at_node(source.volume, path)?;
        let (Some(note), Some(photo)) = (note, photo) else {
            continue;
        };
        // The same photo is in the folder of its year and in those of its albums.
        let Found { item, .. } = found.entry(photo).or_insert_with(|| Found {
            item: Item {
                id: match edited {
                    true => format!("{}/edited", note.node()),
                    false => note.node(),
                },
                name: match edited || note.title.is_empty() {
                    true => name.to_owned(),
                    false => note.title.clone(),
                },
                size: stamp.size as u64,
                uploaded: note.creation_time.as_ref().and_then(Time::millis),
                position: note.position(),
                hidden: note.archived,
                ..Item::default()
            },
            taken: note.taken(),
        });
        item.favorite |= note.favorited;
        let album = albums.get(folder).map(|name| (Kind::Album, *name));
        let people = note
            .people
            .iter()
            .map(|person| (Kind::Person, &*person.name));
        for (kind, name) in album.into_iter().chain(people) {
            if !name.is_empty() {
                groups
                    .entry((kind, name))
                    .or_default()
                    .push(item.id.clone());
            }
        }
    }
    if found.is_empty() {
        return catalog.set_setting(&setting, &hash);
    }

    let volume = catalog.transaction(|catalog| {
        let volume = catalog.cloud(GOOGLE.0, "", GOOGLE.1)?;
        let id = catalog.add_source(volume, "")?;
        if source.kept {
            let sources = catalog.sources()?;
            let own = sources.iter().find(|source| source.id == id);
            catalog.keep_source(own.context("no cloud library")?)?;
        }
        Ok(volume)
    })?;
    drop(catalog);
    let found: Vec<(u32, Found)> = found.into_iter().collect();
    for batch in found.chunks(BATCH) {
        // Others need the catalog, too.
        let mut catalog = shared.catalog.lock().unwrap();
        let left = catalog.transaction(|catalog| {
            let mut left = Vec::new();
            for (photo, Found { item, taken }) in batch {
                left.extend(catalog.at_node(volume, &item.id)?.filter(|p| p != photo));
                catalog.record_copy(*photo, volume, item)?;
                if let Some(taken) = taken {
                    // Better than the time of a file, but not than its name.
                    catalog.use_better_date(*photo, *taken, Origin::FileName)?;
                }
            }
            Ok(left)
        })?;
        shared.check_kept(
            &catalog,
            &batch.iter().map(|(photo, _)| *photo).collect::<Vec<_>>(),
        )?;
        shared.drop_orphans(&mut catalog, &left)?;
    }
    let mut catalog = shared.catalog.lock().unwrap();
    catalog.transaction(|catalog| {
        for ((kind, name), nodes) in &groups {
            catalog.add_to_album(volume, *kind, name, nodes)?;
        }
        catalog.set_setting(&setting, &hash)
    })
}

/// Where it's remembered which notes were read in a folder.
pub fn setting(source: i64) -> String {
    format!("takeout {source}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates;

    #[test]
    fn notes_are_found_whatever_google_calls_them() {
        let notes = [
            "IMG_1.JPG.json",
            "IMG_1.JPG(1).json",
            "IMG_2.JPG.supplemental-metadata.json",
            "IMG_2.JPG.supplemental-metadata(1).json",
            "a photo with quite a long name to tell.jpg.supp.json",
            "one that has a name which is even longer than .json",
            "called (3).jpg.json",
            "IMG_3.HEIC..json",
        ];
        let mut names = Names::default();
        for (at, note) in notes.into_iter().enumerate() {
            names.add("Trip", note, at);
        }
        let find = |name| names.find("Trip", name);
        assert_eq!(find("IMG_1.JPG"), Some((0, false)));
        assert_eq!(find("IMG_1(1).JPG"), Some((1, false)));
        assert_eq!(find("IMG_1-edited.JPG"), Some((0, true)));
        assert_eq!(find("IMG_1-bearbeitet(1).JPG"), Some((1, true)));
        assert_eq!(find("IMG_2.JPG"), Some((2, false)));
        assert_eq!(find("IMG_2(1).JPG"), Some((3, false)));
        let long = "a photo with quite a long name to tell.jpg";
        assert_eq!(find(long), Some((4, false)));
        let longer = "one that has a name which is even longer than t.jpg";
        assert_eq!(find(longer), Some((5, false)));
        assert_eq!(find("called (3).jpg"), Some((6, false)));
        assert_eq!(find("IMG_3.HEIC"), Some((7, false)));
        for other in ["IMG_1-2.JPG", "IMG_1(2).JPG", "IMG_4.JPG", "IMG_1"] {
            assert_eq!(find(other), None, "{other}");
        }
        assert_eq!(names.find("Other", "IMG_1.JPG"), None);
    }

    #[test]
    fn archives_of_an_export_belong_together() {
        let first = export_folder("Users/me/Takeout/Google Fotos/Trip");
        assert_eq!(first, "Google Fotos/Trip");
        assert_eq!(
            first,
            export_folder("Volumes/takeout-2026-003/Google Fotos/Trip")
        );
        assert_eq!(export_folder("Pictures/Trip"), "Pictures/Trip");
        assert_eq!(export_folder("Takeout"), "");
    }

    #[test]
    fn notes_say_what_when_and_where() {
        let note = |more: &str| -> Note {
            let json = format!(
                r#"{{"title": "a.jpg", "imageViews": "3", {more}
                     "photoTakenTime": {{"timestamp": "1700000000", "formatted": "x"}}}}"#
            );
            serde_json::from_str(&json).unwrap()
        };
        let plain = note(r#""geoData": {"latitude": 0.0, "longitude": 0.0, "altitude": 0.0},"#);
        assert_eq!(plain.node(), "a.jpg 1700000000");
        assert_eq!(plain.position(), None);
        let url = note(r#""url": "https://photos.google.com/photo/AF1Qip", "favorited": true,"#);
        assert_eq!((&*url.node(), url.favorited), ("AF1Qip", true));
        // Two places can't both be close to where this runs.
        let hours = [139.7, -74.0].map(|longitude| {
            let place = format!(r#""geoData": {{"latitude": 35.0, "longitude": {longitude}}},"#);
            let utc = 1_700_000_000_000;
            (note(&place).taken().unwrap() - utc) as f64 / 3_600_000.0
        });
        assert!((hours[0] - 9.0).abs() <= 2.5, "{hours:?}");
        assert!((hours[1] + 5.0).abs() <= 2.5, "{hours:?}");
        assert!(dates::civil(dates::day(plain.taken().unwrap())).0 == 2023);
    }
}
