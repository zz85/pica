//! Finds photos by words: in the names of files and albums, the camera, the
//! place, the date, and by what a service sees in them.

use crate::{
    catalog::Catalog,
    dates,
    library::{Columns, Reach, Shared},
    log::{Line, Topic, count},
    photo_set::PhotoSet,
    places::{Town, places},
    stats::Measure,
    view::covers,
    whereabouts::Whereabouts,
};
use anyhow::{Context, Result};
use pica_models::files::Model;
use rayon::prelude::*;
use std::time::Instant;

/// What a search has found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Found {
    /// Empty if somebody looked for photos like another one.
    pub words: String,
    /// That one.
    pub like: Option<u32>,
    /// In the order they are shown.
    pub photos: Vec<u32>,
    /// The list has these parts, with so many photos each.
    pub parts: Vec<(String, u32)>,
    /// Only names were looked at, because somebody is still typing.
    pub quick: bool,
    /// The service that's still looking for more.
    pub asking: Option<&'static str>,
    /// Why a service couldn't be asked.
    pub trouble: Option<String>,
}

impl Found {
    /// Whether somebody looked for the same. One of them may have more photos.
    pub fn is_same_search(&self, other: &Self) -> bool {
        (&self.words, self.like) == (&other.words, other.like)
    }

    /// Whether there's nothing more to come.
    pub fn is_all(&self) -> bool {
        !self.quick && self.asking.is_none()
    }
}

/// Takes what a search has found so far.
pub type Findings<'a> = dyn FnMut(Found) -> Result<()> + 'a;

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

const VIDEOS: [&str; 4] = ["video", "videos", "movie", "movies"];

/// Searches a source, or the library. What's named or described like that comes
/// first, then what looks like it, and then what services have to add. These can take
/// many seconds, so `tell` gets what there is before and after each of their answers.
/// If it fails, nobody wants to know any more.
pub fn search(
    shared: &Shared,
    source: Option<i64>,
    words: &str,
    tell: &mut dyn FnMut(&Found) -> Result<()>,
) -> Result<Found> {
    let words = words.trim();
    let shown = shared.shown_in(source)?;
    let mut found = name(shared, &shown, words)?;
    let mut sources = shared.reader.lock().unwrap().sources()?;
    sources.retain(|s| covers(source, s));
    let mut seen: PhotoSet = found.photos.iter().copied().collect();
    if !words.is_empty() && shared.models.is_ready(Model::Sight) {
        let mut looks = look(shared, &shown, words)?;
        looks.retain(|photo| seen.insert(*photo));
        if !looks.is_empty() {
            let part = ("By what's in them".into(), looks.len() as u32);
            found.parts.push(part);
            found.photos.extend(looks);
        }
    }
    for source in &sources {
        let service = match shared.online.read().unwrap().get(&source.volume) {
            Some(Reach::Cloud(number)) => shared.services[*number].clone(),
            _ => continue,
        };
        if !service.can_search() || words.is_empty() {
            continue;
        }
        found.asking = Some(service.name());
        tell(&found)?;
        let (started, before) = (Instant::now(), found.photos.len());
        let own = found.parts.len();
        let asked = service.search(words, &mut |nodes| {
            let before = found.photos.len();
            {
                let reader = shared.reader.lock().unwrap();
                for node in nodes {
                    let photo = reader.at_node(source.volume, &node)?;
                    let new = photo.filter(|photo| shown.contains(*photo) && seen.insert(*photo));
                    found.photos.extend(new);
                }
            }
            let more = (found.photos.len() - before) as u32;
            if more == 0 {
                return Ok(());
            }
            if found.parts.len() == own {
                let part = format!("{} thinks so", service.name());
                found.parts.push((part, 0));
            }
            found.parts[own].1 += more;
            tell(&found)
        });
        let took = started.elapsed();
        match asked {
            Ok(()) => {
                let stats = &shared.stats;
                stats.note_from(Measure::SearchCloud, service.id(), took, 0);
                let more = count(found.photos.len() - before, "more photo");
                let line = Line::new(Topic::Cloud, service.name(), format!("Found {more}"));
                stats.log.add(line.took(took));
            }
            Err(error) => found.trouble = Some(format!("{error:#}")),
        }
        found.asking = None;
    }
    Ok(found)
}

/// The part of it that takes no time: what's named like that, or from there and then.
pub fn find(shared: &Shared, source: Option<i64>, words: &str) -> Result<Found> {
    let found = name(shared, &shared.shown_in(source)?, words.trim())?;
    Ok(Found {
        quick: true,
        ..found
    })
}

fn name(shared: &Shared, among: &PhotoSet, words: &str) -> Result<Found> {
    let photos = named(shared, among, words)?;
    let part = ("By name, place and date".into(), photos.len() as u32);
    let parts = Some(part).filter(|part| part.1 > 0);
    Ok(Found {
        words: words.to_owned(),
        photos,
        parts: parts.into_iter().collect(),
        ..Found::default()
    })
}

/// Finds photos that look like another one, which is the first of them.
pub fn similar(shared: &Shared, source: Option<i64>, photo: u32) -> Result<Found> {
    let shown = shared.shown_in(source)?;
    let found = shared.sight.alike(photo, |other| shown.contains(other));
    let mut photos = found.context("Pica hasn't looked at this photo yet")?;
    // It may not be here, or be hidden.
    if !shown.contains(photo) {
        photos.remove(0);
    }
    let itself = shown.contains(photo) as u32;
    let others = photos.len() as u32 - itself;
    let mut parts = vec![("This photo".into(), itself), ("Like it".into(), others)];
    parts.retain(|part| part.1 > 0);
    Ok(Found {
        like: Some(photo),
        photos,
        parts,
        ..Found::default()
    })
}

/// Photos that look like what the words say. Some of those can say when or where.
fn look(shared: &Shared, among: &PhotoSet, words: &str) -> Result<Vec<u32>> {
    let people = {
        let reader = shared.reader.lock().unwrap();
        let called = |word: &str| with_people_called(&reader, word);
        let words = words.split_whitespace().map(called);
        words.collect::<Result<Vec<_>>>()?
    };
    let (about, then) = {
        let columns = shared.columns.read().unwrap();
        let whereabouts = shared.whereabouts.get(&columns);
        narrow((&columns, &whereabouts), &people, words)
    };
    if about.is_empty() {
        return Ok(Vec::new());
    }
    let folder = &shared.models.folder;
    if let Some(then) = then {
        let is_then = |photo| among.contains(photo) && then.contains(photo);
        let found = shared.sight.find(folder, &about, is_then)?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    // They may have meant something else, such as a nice day.
    shared
        .sight
        .find(folder, words, |photo| among.contains(photo))
}

/// Photos of everyone with this word in their name.
fn with_people_called(reader: &Catalog, word: &str) -> Result<PhotoSet> {
    let word = word.to_lowercase();
    let mut photos = PhotoSet::default();
    for (person, name) in reader.named_people()? {
        if has(&name, &word) {
            photos.extend(reader.photos_in_album(person)?);
        }
    }
    Ok(photos)
}

/// What's known about all photos, and where others probably were.
type Known<'a> = (&'a Columns, &'a Whereabouts);

/// Tells what words are about from those that say when, where and who. Of these,
/// returns the photos that are from then and there, with them. `people` are the photos
/// of those with such a name, for each word.
fn narrow(facts: Known, people: &[PhotoSet], words: &str) -> (String, Option<PhotoSet>) {
    /// They lead from one to the other.
    const BETWEEN: [&str; 12] = [
        "in", "at", "on", "from", "of", "near", "by", "during", "the", "and", "with", "a",
    ];
    let mut about: Vec<&str> = Vec::new();
    let mut then: Option<PhotoSet> = None;
    for (word, people) in words.split_whitespace().zip(people) {
        let mut photos: PhotoSet = matching(facts, &word.to_lowercase(), true).collect();
        photos.extend(people.iter());
        if photos.is_empty() {
            about.push(word);
            continue;
        }
        match &mut then {
            Some(then) => then.keep(&photos),
            None => then = Some(photos),
        }
    }
    if then.is_some() {
        let is_between = |word: &&str| BETWEEN.contains(&word.to_lowercase().as_str());
        while about.last().is_some_and(is_between) {
            about.pop();
        }
        while about.first().is_some_and(is_between) {
            about.remove(0);
        }
    }
    (about.join(" "), then)
}

/// Photos that have every word somewhere, newest first.
fn named(shared: &Shared, among: &PhotoSet, words: &str) -> Result<Vec<u32>> {
    let texts = shared.texts()?;
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let mut left = among.clone();
    for word in words.split_whitespace() {
        let word = word.to_lowercase();
        let mut found = PhotoSet::default();
        texts.find(&word, &mut found);
        {
            let reader = shared.reader.lock().unwrap();
            found.extend(reader.photos_in_albums_like(&word)?);
        }
        {
            let columns = shared.columns.read().unwrap();
            let whereabouts = shared.whereabouts.get(&columns);
            found.extend(matching((&columns, &whereabouts), &word, false));
        }
        left.keep(&found);
    }
    let columns = shared.columns.read().unwrap();
    let taken = |photo: u32| columns.taken.get(photo as usize).copied().unwrap_or(0);
    let mut left: Vec<(i64, u32)> = left.iter().map(|photo| (taken(photo), photo)).collect();
    left.par_sort_unstable_by(|a, b| b.cmp(a));
    Ok(left.into_iter().map(|(_, photo)| photo).collect())
}

/// Photos taken at a place or in a time that's called like this, or videos if that's the
/// word. If it has to be `whole`, the beginning of a place isn't enough.
fn matching<'a>(
    (columns, whereabouts): Known<'a>,
    word: &str,
    whole: bool,
) -> impl Iterator<Item = u32> + use<'a> {
    let year: Option<i16> = word.parse().ok().filter(|year| (1800..2200).contains(year));
    let month = MONTHS
        .iter()
        .position(|month| *month == word || word.len() == 3 && month.starts_with(word));
    let month = month.map(|month| month as i8 + 1);
    let is_video = |name: &&str| match whole {
        true => **name == *word,
        false => word.len() > 2 && name.starts_with(word),
    };
    let videos = VIDEOS.iter().any(is_video).then_some(&*columns.videos);
    let (places, word) = (places(), word.to_owned());
    let is_there = move |town: Town| {
        let names = [
            Some(places.name(town)),
            places.region(town),
            Some(places.country(town)),
        ];
        let is_one = |name: &&str| match whole {
            true => word.chars().count() > 3 && has(name, &word),
            false => begins(name, &word),
        };
        names.iter().flatten().any(is_one)
    };
    // Many photos are from each of a few towns.
    let mut known: Vec<Option<bool>> = vec![None; places.count()];
    let photos = (0..).zip(columns.towns.iter().zip(&columns.taken));
    photos.filter_map(move |(photo, (town, taken))| {
        let town = town.or_else(|| whereabouts.town(photo));
        let there = town
            .is_some_and(|town| *known[places.number(town)].get_or_insert_with(|| is_there(town)));
        let then = (year.is_some() || month.is_some()) && {
            let (its_year, its_month, _) = dates::civil(dates::day(*taken));
            year == Some(its_year) || month == Some(its_month)
        };
        let plays = videos.is_some_and(|videos| videos.contains_key(&photo));
        (there || then || plays).then_some(photo)
    })
}

/// Whether a word of a name begins like this.
fn begins(name: &str, word: &str) -> bool {
    let name = name.to_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    words.any(|own| own.starts_with(word))
}

/// Whether that's a word of a name.
fn has(name: &str, word: &str) -> bool {
    let name = name.to_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric());
    words.any(|own| own == word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_by_their_words() {
        assert!(begins("Greater London", "lond") && begins("Saint-Denis", "denis"));
        assert!(!begins("Greater London", "ond") && !begins("Paris", "pariss"));
    }

    #[test]
    fn dates_are_words_too() {
        let taken = |text: &str| dates::from_name(text).unwrap();
        let columns = Columns {
            taken: vec![
                taken("2023-05-01 10:00:00"),
                taken("2024-05-01 10:00:00"),
                taken("2023-12-31 23:59:59"),
            ],
            towns: vec![None; 3],
            videos: std::sync::Arc::new([(1, 12.5), (2, 0.0)].into()),
            ..Columns::default()
        };
        let nowhere = Whereabouts::default();
        let found = |word| matching((&columns, &nowhere), word, false).collect::<Vec<_>>();
        assert_eq!(found("2023"), [0, 2]);
        assert_eq!(found("may"), [0, 1]);
        assert_eq!(found("dec"), [2]);
        assert!(found("de").is_empty() && found("20").is_empty());
        for word in ["video", "videos", "movies", "vid"] {
            assert_eq!(found(word), [1, 2], "{word}");
        }
        assert!(found("vi").is_empty() && found("videotape").is_empty());

        let narrow = |words: &str| {
            let ada = |word| [1, 2].into_iter().filter(move |_| word == "Ada").collect();
            let people: Vec<PhotoSet> = words.split(' ').map(ada).collect();
            let (about, then) = narrow((&columns, &nowhere), &people, words);
            (about, then.unwrap_or_default().iter().collect())
        };
        assert_eq!(narrow("Snow in 2023"), ("Snow".into(), vec![0, 2]));
        assert_eq!(narrow("May 2023 dogs"), ("dogs".into(), vec![0]));
        assert_eq!(narrow("cat on the mat"), ("cat on the mat".into(), vec![]));
        assert_eq!(narrow("may 2024"), (String::new(), vec![1]));
        assert_eq!(narrow("videos of dogs"), ("dogs".into(), vec![1, 2]));
        assert_eq!(narrow("vid of dogs"), ("vid of dogs".into(), vec![]));
        assert_eq!(narrow("Ada on a beach"), ("beach".into(), vec![1, 2]));
        assert_eq!(
            narrow("a beach with Ada in 2024"),
            ("beach".into(), vec![1])
        );
    }
}
