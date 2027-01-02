//! A service that is really a folder. Tests and pictures of the app use it in
//! place of real ones.
//!
//! The folder has `library.json`, which can change at any time, and the photos
//! it mentions.

use crate::{
    About, Album, Answers, Arrived, Change, Digest, Item, Kind, Link, Listing, OnItsWay, Outcome,
    Saved, Service, Size, Trouble, Upload, Uploaded, keep, partial,
};
use anyhow::{Context, Result, ensure};
use md5::{Digest as _, Md5};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

/// What `library.json` says.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// Whose it is. Nobody is signed in if it's empty.
    pub owner: String,
    /// What the user has to copy first, on a page that doesn't exist. Then it's
    /// empty, as it is if the sign-in comes from elsewhere.
    pub code: String,
    /// That page, if there is one. Tests have it on this computer.
    pub page: Option<String>,
    /// Nobody gets in before the user allows it on another device. That takes them so
    /// many milliseconds.
    pub locked: Option<u64>,
    /// What goes wrong while the list comes in, if anything.
    pub breaks: String,
    /// How long that takes, in milliseconds.
    pub slow: u64,
    pub photos: Vec<Photo>,
    /// Photos by their ID.
    pub albums: BTreeMap<String, Vec<String>>,
    pub people: BTreeMap<String, Vec<String>>,
    pub places: BTreeMap<String, Vec<String>>,
    pub things: BTreeMap<String, Vec<String>>,
    /// What links show to anyone who has their address, by what they're called. One that
    /// was ended shows nothing.
    pub links: BTreeMap<String, Vec<String>>,
    /// Gives checksums like Google does, rather than like Amazon.
    pub sha1: bool,
    /// Lets nobody change anything.
    pub read_only: bool,
}

impl Library {
    pub fn load(folder: &Path) -> Result<Self> {
        let json = std::fs::read(folder.join("library.json"))?;
        Ok(serde_json::from_slice(&json)?)
    }

    pub fn save(&self, folder: &Path) -> Result<()> {
        let json = serde_json::to_string(self)?;
        Ok(std::fs::write(folder.join("library.json"), json)?)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Photo {
    pub id: String,
    pub name: String,
    /// The original, from the folder.
    pub file: PathBuf,
    /// "2026-01-31T12:00:00"
    pub taken: String,
    pub width: u32,
    pub height: u32,
    /// How long it is, if it's a video. Then the folder also has "still" with its name.
    pub seconds: Option<f64>,
    /// The moving part, from the folder, if it's a Live Photo.
    pub clip: Option<PathBuf>,
    pub position: Option<(f64, f64)>,
    pub favorite: bool,
    pub hidden: bool,
    pub trashed: bool,
    pub reduced: bool,
    /// Doesn't say what the checksum is.
    pub vague: bool,
    /// Can't be changed.
    pub fixed: bool,
}

pub struct Pretend {
    id: &'static str,
    name: &'static str,
    door: &'static str,
    folder: PathBuf,
    /// The code that was used to sign in.
    used: Mutex<Option<String>>,
    /// The user has allowed it. That's forgotten with the program.
    unlocked: Mutex<bool>,
    /// What was asked for, in order.
    log: Mutex<Vec<String>>,
    /// Held while something changes.
    changing: Mutex<()>,
    /// What the last list had.
    listed: Mutex<Option<Listed>>,
}

struct Listed {
    mark: String,
    items: BTreeMap<String, Item>,
    albums: BTreeMap<String, (Album, Vec<String>)>,
}

/// What's known of a library after any number of lists, for tests. It does with them
/// what the catalog does.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    pub items: BTreeMap<String, Item>,
    pub albums: BTreeMap<String, (Album, Vec<String>)>,
    pub mark: Option<String>,
}

/// What was in one list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct News {
    pub whole: bool,
    /// The IDs of photos and albums that were new or different, in order.
    pub photos: Vec<String>,
    pub albums: Vec<String>,
}

impl Known {
    pub fn update(&mut self, service: &dyn Service, notes: &Path) -> Result<News> {
        let mut arrived = BTreeMap::new();
        let listing = service.list(notes, self.mark.as_deref(), &mut |photos| {
            arrived.extend(photos.into_iter().map(|photo| (photo.id.clone(), photo)));
            Ok(())
        })?;
        let mut news = News {
            whole: listing.whole,
            ..News::default()
        };
        if listing.whole {
            self.items.retain(|id, _| arrived.contains_key(id));
            self.albums.clear();
        }
        arrived.retain(|id, _| !listing.gone.contains(id));
        news.photos.extend(arrived.keys().cloned());
        self.items.extend(arrived);
        listing.gone.iter().for_each(|id| _ = self.items.remove(id));
        for (album, mut photos) in listing.albums {
            photos.sort();
            news.albums.push(album.id.clone());
            self.albums.insert(album.id.clone(), (album, photos));
        }
        news.albums.sort();
        for id in &listing.gone_albums {
            self.albums.remove(id);
        }
        self.mark = Some(listing.mark);
        Ok(news)
    }
}

impl Pretend {
    pub fn new(id: &'static str, name: &'static str, folder: &Path) -> Self {
        Self {
            id,
            name,
            door: id,
            folder: folder.to_owned(),
            used: Mutex::default(),
            unlocked: Mutex::default(),
            log: Mutex::default(),
            changing: Mutex::default(),
            listed: Mutex::default(),
        }
    }

    /// Another account at the same service.
    pub fn behind(self, door: &'static str) -> Self {
        Self { door, ..self }
    }

    /// Everything asked for since the last time.
    pub fn log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.lock().unwrap())
    }

    fn library(&self, call: String) -> Result<Library> {
        self.log.lock().unwrap().push(call);
        let library = Library::load(&self.folder)?;
        if library.owner.is_empty() || !library.code.is_empty() {
            return Err(Trouble(format!("Sign in to {}, then connect again", self.name)).into());
        }
        if library.locked.is_some() && !*self.unlocked.lock().unwrap() {
            return Err(Trouble(format!("{} is locked. Connect again", self.name)).into());
        }
        Ok(library)
    }

    fn find(&self, library: Library, id: &str) -> Result<Photo> {
        let found = library.photos.into_iter().find(|photo| photo.id == id);
        found.with_context(|| format!("there's no {id}"))
    }

    fn save(&self, library: &Library) -> Result<()> {
        // In one step, because others may be reading it.
        let next = self.folder.join("next");
        std::fs::write(&next, serde_json::to_string(library)?)?;
        Ok(std::fs::rename(next, self.folder.join("library.json"))?)
    }

    fn change_one(&self, library: &mut Library, change: &Change, id: &str) -> Result<()> {
        let mut photos = library.photos.iter_mut();
        let photo = photos.find(|photo| photo.id == id);
        let photo = photo.with_context(|| format!("there's no {id}"))?;
        ensure!(!photo.fixed, "{} can't be changed", photo.name);
        match change {
            Change::Favorite(on) => photo.favorite = *on,
            Change::Hidden(on) => photo.hidden = *on,
            Change::Trashed(on) => photo.trashed = *on,
            Change::Album { id: album, inside } => {
                let mut albums = library.albums.iter_mut();
                let found = albums.find(|(name, _)| name.to_lowercase() == *album);
                let photos = found.context("there's no such album")?.1;
                photos.retain(|photo| photo != id);
                photos.extend(inside.then(|| id.to_owned()));
            }
        }
        Ok(())
    }

    fn digest(&self, sha1: bool, data: &[u8]) -> Digest {
        match sha1 {
            true => Digest::Sha1(sha1::Sha1::digest(data).into()),
            false => Digest::Md5(Md5::digest(data).into()),
        }
    }

    fn item(&self, photo: Photo, sha1: bool) -> Result<Item> {
        let data = std::fs::read(self.folder.join(&photo.file))?;
        let taken = photo.taken.parse::<jiff::civil::DateTime>().ok();
        let taken = taken.and_then(|at| at.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok());
        Ok(Item {
            id: photo.id,
            name: photo.name,
            size: data.len() as u64,
            digest: (!photo.vague).then(|| self.digest(sha1, &data)),
            taken: taken.map(|at| at.timestamp().as_millisecond()),
            width: photo.width,
            height: photo.height,
            seconds: photo.seconds,
            position: photo.position,
            favorite: photo.favorite,
            hidden: photo.hidden,
            trashed: photo.trashed,
            reduced: photo.reduced,
            ..Item::default()
        })
    }
}

impl Service for Pretend {
    fn id(&self) -> &'static str {
        self.id
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn door(&self) -> &'static str {
        self.door
    }

    fn sign_in_page(&self) -> Option<&'static str> {
        let library = Library::load(&self.folder).ok()?;
        let page = library.page.map(|page| &*page.leak());
        (!library.code.is_empty()).then(|| page.unwrap_or("https://example.com/sign-in"))
    }

    fn sign_in(&self, code: &str) -> Result<String> {
        let mut library = Library::load(&self.folder)?;
        ensure!(library.code == code, "{} doesn't know this code", self.name);
        *self.used.lock().unwrap() = Some(std::mem::take(&mut library.code));
        self.save(&library)?;
        Ok(library.owner)
    }

    fn sign_out(&self) -> Result<()> {
        self.log.lock().unwrap().push("sign out".into());
        if let Some(code) = self.used.lock().unwrap().take() {
            let library = Library {
                code,
                ..Library::load(&self.folder)?
            };
            self.save(&library)?;
        }
        Ok(())
    }

    fn unlock(&self, tell: &dyn Fn(&str)) -> Result<()> {
        let mut unlocked = self.unlocked.lock().unwrap();
        let library = Library::load(&self.folder)?;
        // Nobody is asked before they've signed in.
        let is_locked = library.code.is_empty() && !*unlocked;
        if let Some(time) = library.locked.filter(|_| is_locked) {
            self.log.lock().unwrap().push("unlock".into());
            tell("Your other device asks whether to allow this. Allow it there");
            std::thread::sleep(Duration::from_millis(time));
            *unlocked = true;
        }
        Ok(())
    }

    fn connect(&self) -> Result<String> {
        Ok(self.library("connect".into())?.owner)
    }

    fn list(&self, _: &Path, since: Option<&str>, arrived: &mut Arrived) -> Result<Listing> {
        let library = self.library("list".into())?;
        let photos = library.photos.iter().cloned();
        let items = photos.map(|photo| self.item(photo, library.sha1));
        let items = items.collect::<Result<Vec<_>>>()?;
        let mut last = self.listed.lock().unwrap();
        let before = last.take_if(|last| Some(&*last.mark) == since);
        let is_new = |item: &&Item| {
            let before = before
                .as_ref()
                .and_then(|before| before.items.get(&item.id));
            before != Some(*item)
        };
        let new: Vec<Item> = items.iter().filter(is_new).cloned().collect();
        // The rest takes its time.
        let (first, rest) = new.split_at(new.len().div_ceil(2));
        arrived(first.to_vec())?;
        std::thread::sleep(Duration::from_millis(library.slow));
        if !library.breaks.is_empty() {
            *last = before;
            anyhow::bail!("{}", library.breaks);
        }
        arrived(rest.to_vec())?;
        let albums = library.albums.into_iter().map(|(name, photos)| {
            let album = Album {
                kind: Kind::Album,
                id: name.to_lowercase(),
                name,
                photos: photos.len() as u32,
            };
            (album.id.clone(), (album, photos))
        });
        let items = items.into_iter().map(|item| (item.id.clone(), item));
        let now = Listed {
            mark: jiff::Timestamp::now().to_string(),
            items: items.collect(),
            albums: albums.collect(),
        };
        let mut listing = Listing {
            whole: before.is_none(),
            albums: now.albums.values().cloned().collect(),
            mark: now.mark.clone(),
            ..Listing::default()
        };
        if let Some(before) = before {
            let same = |album: &(Album, Vec<String>)| before.albums.get(&album.0.id) == Some(album);
            listing.albums.retain(|album| !same(album));
            let gone = before.items.into_keys();
            let gone = gone.filter(|id| !now.items.contains_key(id));
            listing.gone.extend(gone);
            let gone = before.albums.into_keys();
            let gone = gone.filter(|id| !now.albums.contains_key(id));
            listing.gone_albums.extend(gone);
        }
        *last = Some(now);
        Ok(listing)
    }

    fn groups(&self) -> Result<Vec<Album>> {
        let library = self.library("groups".into())?;
        let all = [
            (Kind::Person, library.people),
            (Kind::Place, library.places),
            (Kind::Thing, library.things),
        ];
        let groups = all.into_iter().flat_map(|(kind, groups)| {
            groups.into_iter().map(move |(name, photos)| Album {
                kind,
                id: name.to_lowercase(),
                name,
                photos: photos.len() as u32,
            })
        });
        Ok(groups.collect())
    }

    fn members(&self, kind: Kind, id: &str) -> Result<Vec<String>> {
        let library = self.library(format!("members {id}"))?;
        let groups = match kind {
            Kind::Album => library.albums,
            Kind::Person => library.people,
            Kind::Place => library.places,
            Kind::Thing => library.things,
        };
        let found = groups
            .into_iter()
            .find(|(name, _)| name.to_lowercase() == id);
        Ok(found.with_context(|| format!("there's no {id}"))?.1)
    }

    fn can_search(&self) -> bool {
        true
    }

    /// Finds things, and takes its time for each.
    fn search(&self, words: &str, arrived: &mut Answers) -> Result<()> {
        let library = self.library(format!("search {words}"))?;
        let words = words.to_lowercase();
        let found = library.things.into_iter();
        let found = found.filter(|(name, _)| words.contains(&name.to_lowercase()));
        for (_, photos) in found {
            std::thread::sleep(Duration::from_millis(library.slow));
            arrived(photos)?;
        }
        Ok(())
    }

    fn about(&self, id: &str) -> Result<About> {
        let library = self.library(format!("about {id}"))?;
        let names = |groups: BTreeMap<String, Vec<String>>| -> Vec<String> {
            let groups = groups.into_iter();
            let inside = groups.filter(|(_, photos)| photos.iter().any(|photo| photo == id));
            inside.map(|(name, _)| name).collect()
        };
        Ok(About {
            people: names(library.people),
            place: names(library.places).pop(),
            things: names(library.things),
        })
    }

    fn picture(&self, id: &str, size: Size, _: bool) -> Result<Vec<u8>> {
        let library = self.library(format!("{size:?} {id}"))?;
        let photo = self.find(library, id)?;
        if photo.seconds.is_some() {
            let still = format!("still {}", photo.file.display());
            return Ok(std::fs::read(self.folder.join(still))?);
        }
        let small = self.folder.join(format!("small {}", photo.file.display()));
        if size == Size::Small && small.exists() {
            return Ok(std::fs::read(small)?);
        }
        Ok(std::fs::read(self.folder.join(photo.file))?)
    }

    /// A video comes in ten parts, and takes its time for each.
    fn download(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<Saved> {
        let library = self.library(format!("download {id}"))?;
        let pause = Duration::from_millis(library.slow / 10);
        let photo = self.find(library, id)?;
        let mut file = partial(folder)?;
        let data = std::fs::read(self.folder.join(&photo.file))?;
        let mut there = 0;
        for part in data.chunks(data.len().div_ceil(10).max(1)) {
            if photo.seconds.is_some() {
                std::thread::sleep(pause);
            }
            file.write_all(part)?;
            there += part.len() as u64;
            ensure!(on_its_way(there), "stopped");
        }
        let mut clip = None;
        if let Some(from) = &photo.clip {
            let mut file = partial(folder)?;
            file.write_all(&std::fs::read(self.folder.join(from))?)?;
            clip = Some((file, "mov".into()));
        }
        let file = keep(file, clip, folder, &photo.name)?;
        Ok(Saved { file, whole: true })
    }

    fn moves(&self, id: &str) -> bool {
        let photo = Library::load(&self.folder).and_then(|library| self.find(library, id));
        photo.is_ok_and(|photo| photo.clip.is_some())
    }

    fn clip(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<PathBuf> {
        let library = self.library(format!("clip {id}"))?;
        std::thread::sleep(Duration::from_millis(library.slow));
        let clip = self.find(library, id)?.clip.context("it has no clip")?;
        let data = std::fs::read(self.folder.join(clip))?;
        ensure!(on_its_way(data.len() as u64), "stopped");
        let to = folder.join("clip.mov");
        std::fs::write(&to, data)?;
        Ok(to)
    }

    fn can(&self, _: &Change) -> bool {
        Library::load(&self.folder).is_ok_and(|library| !library.read_only)
    }

    fn change(&self, change: &Change, ids: &[String]) -> Outcome {
        let _changing = self.changing.lock().unwrap();
        let mut outcome = Outcome::default();
        let mut library = match self.library(format!("{change:?} {}", ids.join(" "))) {
            Ok(library) => library,
            Err(error) => {
                outcome.error = Some(error);
                return outcome;
            }
        };
        for id in ids {
            match self.change_one(&mut library, change, id) {
                Ok(()) => outcome.done.push(id.clone()),
                Err(error) => _ = outcome.error.get_or_insert(error),
            }
        }
        if let Err(error) = self.save(&library) {
            outcome.done.clear();
            outcome.error = Some(error);
        }
        outcome
    }

    fn new_album(&self, name: &str, ids: &[String]) -> Result<(String, Outcome)> {
        let id = name.to_lowercase();
        {
            let _changing = self.changing.lock().unwrap();
            let mut library = self.library(format!("new album {name}"))?;
            library.albums.insert(name.to_owned(), Vec::new());
            self.save(&library)?;
        }
        let inside = Change::Album {
            id: id.clone(),
            inside: true,
        };
        Ok((id, self.change(&inside, ids)))
    }

    fn page(&self, id: &str) -> Result<String> {
        self.library(format!("page {id}"))?;
        Ok(format!("https://example.com/{}/{id}", self.door))
    }

    /// Only Amazon does, as it is now.
    fn can_share(&self) -> bool {
        self.id == "amazon" && self.can(&Change::Trashed(true))
    }

    fn share(&self, name: &str, ids: &[String]) -> Result<Link> {
        let _changing = self.changing.lock().unwrap();
        let mut library = self.library(format!("share {name}"))?;
        for id in ids {
            let mut photos = library.photos.iter();
            let found = photos.any(|photo| photo.id == *id && !photo.fixed);
            ensure!(found, "{id} can't be shared");
        }
        let id = format!("link-{}", library.links.len() + 1);
        library.links.insert(id.clone(), ids.to_vec());
        self.save(&library)?;
        let address = format!("https://example.com/share/{id}");
        Ok(Link { id, address })
    }

    fn set_shared(&self, link: &str, ids: &[String], on: bool) -> Result<()> {
        let _changing = self.changing.lock().unwrap();
        let mut library = self.library(format!("{link} {}", if on { "on" } else { "off" }))?;
        let shown = library.links.get_mut(link).context("the link is gone")?;
        *shown = if on { ids.to_vec() } else { Vec::new() };
        self.save(&library)
    }

    fn can_upload(&self) -> bool {
        self.can(&Change::Trashed(true))
    }

    fn upload(&self, photo: &Upload) -> Result<Uploaded> {
        let _changing = self.changing.lock().unwrap();
        let mut library = self.library(format!("upload {}", photo.name))?;
        let data = std::fs::read(&photo.file)?;
        for known in &library.photos {
            if std::fs::read(self.folder.join(&known.file))? == data {
                return Ok(Uploaded {
                    id: known.id.clone(),
                    was_there: true,
                    with_clip: false,
                });
            }
        }
        let id = format!("new-{}", library.photos.len());
        std::fs::write(self.folder.join(&id), data)?;
        let taken = photo.taken.map(jiff::Timestamp::from_millisecond);
        let taken = taken.transpose()?.unwrap_or_default();
        library.photos.push(Photo {
            id: id.clone(),
            name: photo.name.clone(),
            file: id.clone().into(),
            taken: taken.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
            ..Photo::default()
        });
        self.save(&library)?;
        Ok(Uploaded {
            id,
            was_there: false,
            with_clip: photo.clip.is_some(),
        })
    }
}
