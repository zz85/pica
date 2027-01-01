//! Finds every list that a photo is in, so that the user can go there from wherever
//! they came across it.

use crate::{
    catalog::{Source, Spot},
    library::Shared,
    view::{EVERYTHING, Folder, Part, is_same_name},
};
use anyhow::Result;
use pica_cloud::Kind;
use pica_models::THINGS;
use std::sync::Arc;

/// A list that a photo is in.
#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    /// The one that's there. It can be another version than the one asked about.
    pub photo: u32,
    pub source: Option<i64>,
    pub part: Part,
    /// What it's called, if it isn't always the same.
    pub name: String,
    /// The drive or cloud library it's on, and where there.
    pub within: String,
    /// For albums and what's like them.
    pub kind: Option<Kind>,
}

/// Those with the most in them come first: everything, the library, folders, cloud
/// libraries, and then albums, people, places and things.
pub fn find(shared: &Shared, photo: u32) -> Result<Vec<Home>> {
    let mut versions = shared.versions.groups().all(photo);
    versions.retain(|other| *other != photo);
    versions.insert(0, photo);

    let reader = shared.reader.lock().unwrap();
    let sources = reader.sources()?;
    let mut spots = Vec::new();
    for photo in versions {
        spots.extend(reader.spots(photo)?.into_iter().map(|spot| (photo, spot)));
    }
    let home = |photo, source, part| Home {
        photo,
        source,
        part,
        name: String::new(),
        within: String::new(),
        kind: None,
    };
    let holds = |source: &Source, spot: &Spot| {
        !spot.trashed && !spot.hidden && source.contains(spot.volume, &spot.path)
    };
    let mut homes = Vec::new();
    // With a single source, that's everything.
    let mut all = sources.iter();
    let shown = |spot: &Spot| all.any(|source| holds(source, spot));
    if sources.len() > 1 && spots.iter().map(|(_, spot)| spot).any(shown) {
        homes.push(home(photo, Some(EVERYTHING), Part::All));
    }
    let mut kept = sources.iter().filter(|source| source.kept);
    if kept.any(|source| spots.iter().any(|(_, spot)| holds(source, spot))) {
        homes.push(home(photo, None, Part::All));
    }
    for (photo, spot) in spots.iter().filter(|(_, spot)| !spot.in_cloud) {
        let (folder, _) = spot.path.rsplit_once('/').unwrap_or(("", &spot.path));
        // The smallest one that it's in.
        let around = sources
            .iter()
            .filter(|source| source.contains(spot.volume, &spot.path));
        let Some(source) = around.max_by_key(|source| source.path.len()) else {
            continue;
        };
        let part = Part::Folder(Arc::new(Folder {
            volume: spot.volume,
            path: folder.into(),
        }));
        homes.push(Home {
            name: match folder.rsplit('/').next() {
                Some("") | None => source.drive.clone(),
                Some(last) => last.into(),
            },
            within: match folder.is_empty() {
                true => source.title(),
                false => format!("{} · {folder}", source.title()),
            },
            ..home(*photo, Some(source.id), part)
        });
    }
    for (photo, spot) in spots.iter().filter(|(_, spot)| spot.in_cloud) {
        let Some(source) = sources.iter().find(|source| source.volume == spot.volume) else {
            continue;
        };
        let part = match (spot.trashed, spot.hidden) {
            (true, _) => Part::Trash,
            (_, true) => Part::Hidden,
            _ => Part::All,
        };
        homes.push(Home {
            name: source.title(),
            ..home(*photo, Some(source.id), part)
        });
    }
    let (mut albums, mut people) = (Vec::new(), Vec::new());
    for (photo, spot) in spots.iter().filter(|(_, spot)| !spot.trashed) {
        let source = sources.iter().find(|source| source.volume == spot.volume);
        for album in reader.albums_with(*photo, spot.file)? {
            if album.is_own && album.kind == Kind::Person {
                people.push((*photo, album));
                continue;
            }
            // Pica's own can have photos from anywhere in them.
            let (source, within) = match source.filter(|_| !album.is_own) {
                Some(source) => (source.id, source.title()),
                None => (EVERYTHING, String::new()),
            };
            albums.push(Home {
                name: album.name,
                within,
                kind: Some(album.kind),
                ..home(*photo, Some(source), Part::Album(album.id))
            });
        }
    }
    // Those of a service are in there already.
    let is_known = |albums: &[Home], name: &str| {
        let mut things = albums
            .iter()
            .filter(|album| album.kind == Some(Kind::Thing));
        things.any(|album| is_same_name(&album.name, name))
    };
    // The first is the one with most in it.
    let mut lists = homes.iter();
    let list = lists.find(|home| matches!(home.part, Part::All | Part::Folder(_)));
    let source = list.and_then(|home| home.source);
    let is_shown = |photo: u32| {
        let shown = &shared.columns.read().unwrap().shown;
        shown.get(photo as usize).is_some_and(|shown| *shown)
    };
    for (photo, _) in spots.iter().filter(|(photo, _)| is_shown(*photo)) {
        for thing in shared.sight.things(*photo) {
            let name = THINGS[usize::from(thing)].name;
            if !is_known(&albums, name) {
                albums.push(Home {
                    name: name.into(),
                    kind: Some(Kind::Thing),
                    ..home(*photo, source, Part::Thing(thing))
                });
            }
        }
    }
    for (photo, person) in people {
        // Those without a name say nothing. A service's are in there already.
        if !person.name.is_empty() {
            albums.retain(|album| {
                album.kind != Some(Kind::Person) || !is_same_name(&album.name, &person.name)
            });
            albums.push(Home {
                name: person.name,
                kind: Some(Kind::Person),
                ..home(photo, source, Part::Album(person.id))
            });
        }
    }
    albums.sort_by_key(|album| album.kind.map(|kind| kind as u8));
    homes.append(&mut albums);
    let mut seen: Vec<(Option<i64>, Part)> = Vec::new();
    homes.retain(|home| {
        let place = (home.source, home.part.clone());
        let new = !seen.contains(&place);
        seen.push(place);
        new
    });
    Ok(homes)
}
