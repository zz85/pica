//! Photo libraries that live on somebody else's computer.
//!
//! Every [`Service`] tells what it has in the same words, so that the rest of
//! Pica can list, link, preview and download without knowing which one it is.
//!
//! What's online only changes when the user does something to it, and nothing
//! here can delete anything for good: photos go to the service's own trash.

pub mod amazon;
#[cfg(any(windows, test))]
mod credentials;
pub mod fetch;
pub mod google;
mod http;
pub mod icloud;
#[cfg(target_os = "macos")]
mod keychain;
#[cfg(target_os = "linux")]
mod keyring;
pub mod motion;
mod notes;
mod pacing;
#[cfg(feature = "pretend")]
pub mod pretend;
pub mod release;
mod session;
mod store;

use anyhow::{Result, anyhow};
use std::{
    collections::HashSet,
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    time::Duration,
};
use tempfile::NamedTempFile;

/// How large a picture of a photo should be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// Looks sharp in the grid.
    Small,
    /// About so many pixels on its longest side, or what the service has ready.
    Screen(u32),
    /// Every pixel there is. The longest side has so many.
    Full(u32),
}

/// Takes photos that have come in. If it fails, there's no use for more.
pub type Arrived<'a> = dyn FnMut(Vec<Item>) -> Result<()> + 'a;
/// Takes what a search has found, by their IDs, as it arrives.
pub type Answers<'a> = dyn FnMut(Vec<String>) -> Result<()> + 'a;
/// Hears how many bytes of a file are there, and says whether to go on.
pub type OnItsWay<'a> = dyn Fn(u64) -> bool + 'a;

/// A photo library online. Calls can take a while, and come from any thread.
pub trait Service: Send + Sync {
    /// Identifies the service in the catalog. Never changes.
    fn id(&self) -> &'static str;

    fn name(&self) -> &'static str;

    /// Identifies this way into the service. There's one for each account that can
    /// be connected at the same time, with a sign-in of its own. Never changes.
    fn door(&self) -> &'static str {
        self.id()
    }

    /// A page where the user has to sign in before this can connect. Nothing if
    /// there's a sign-in, or if it comes from another app.
    fn sign_in_page(&self) -> Option<&'static str> {
        None
    }

    /// Finishes signing in with what the user copied there. Returns whose library
    /// that opens, like [`connect`](Self::connect).
    fn sign_in(&self, _code: &str) -> Result<String> {
        anyhow::bail!("{} has a sign-in of its own", self.name())
    }

    /// Forgets that sign-in. Nothing to do if it comes from another app.
    fn sign_out(&self) -> Result<()> {
        Ok(())
    }

    /// Opens a library that the user has locked, if there's more to it than a sign-in.
    /// Only called when the user wants to connect, because it may ask them on another
    /// device. `tell` gets what they have to do there.
    fn unlock(&self, _tell: &dyn Fn(&str)) -> Result<()> {
        Ok(())
    }

    /// Checks the sign-in, which may ask the user. Returns whose library it is.
    fn connect(&self) -> Result<String>;

    /// What's in the library, or what has changed there `since` an earlier list
    /// called itself [this](Listing::mark). `notes` is a folder where the service can
    /// leave what it needs for that.
    ///
    /// `arrived` gets the photos as they come in, because the first time can take
    /// minutes. It may get one twice, and then the last one counts. What's returned
    /// says the rest, such as which photos are gone. Until all of that is saved, the
    /// next list has to be since the same one as this.
    fn list(&self, notes: &Path, since: Option<&str>, arrived: &mut Arrived) -> Result<Listing>;

    /// What the service itself has found in the photos: people, places, things.
    /// Who or what is in each comes from [`members`](Self::members).
    fn groups(&self) -> Result<Vec<Album>> {
        Ok(Vec::new())
    }

    /// The photos in one of those.
    fn members(&self, _kind: Kind, _id: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Whether it can find photos by what's in them.
    fn can_search(&self) -> bool {
        false
    }

    /// Finds photos that fit some words. That can take many seconds, so `arrived`
    /// gets them as they come in, the best first. If it fails, that's the end of it.
    fn search(&self, _words: &str, _arrived: &mut Answers) -> Result<()> {
        Ok(())
    }

    /// What the service sees in one photo.
    fn about(&self, _id: &str) -> Result<About> {
        Ok(About::default())
    }

    /// A JPEG of a photo. `urgent` if somebody is looking at it.
    fn picture(&self, id: &str, size: Size, urgent: bool) -> Result<Vec<u8>>;

    /// Saves an original in a folder, under a name that isn't taken. What's there
    /// is what was uploaded, or it's an error. `on_its_way` hears how many bytes are
    /// there so far, and says whether to go on.
    fn download(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<Saved>;

    /// Whether it's a Live Photo, going by the last list.
    fn moves(&self, _id: &str) -> bool {
        false
    }

    /// Saves only the moving part of a Live Photo in a folder, or all of it if that's in
    /// the same file.
    fn clip(&self, _id: &str, _folder: &Path, _on_its_way: &OnItsWay) -> Result<PathBuf> {
        anyhow::bail!("{} doesn't give out what moves", self.name())
    }

    /// Whether the service lets the user do this to a photo.
    fn can(&self, _change: &Change) -> bool {
        false
    }

    /// Does something to photos. Doing it twice is the same as doing it once.
    fn change(&self, _change: &Change, _ids: &[String]) -> Outcome {
        Outcome::default()
    }

    /// Makes an album with these photos in it. Returns its ID.
    fn new_album(&self, name: &str, _ids: &[String]) -> Result<(String, Outcome)> {
        anyhow::bail!("{} can't make {name}", self.name())
    }

    /// Where whoever is signed in to the service sees a photo in a browser. That's no
    /// secret: for anyone else, there's nothing.
    fn page(&self, _id: &str) -> Result<String> {
        anyhow::bail!("{} has no pages for photos", self.name())
    }

    /// Whether [`share`](Self::share) works.
    fn can_share(&self) -> bool {
        false
    }

    /// Makes an address where anyone who has it sees these photos, without signing in.
    /// If it's an error, nobody does.
    fn share(&self, name: &str, _ids: &[String]) -> Result<Link> {
        anyhow::bail!("{} can't share {name}", self.name())
    }

    /// Has an address show nothing any more, or these photos again. They stay in the
    /// library either way.
    fn set_shared(&self, _link: &str, _ids: &[String], _on: bool) -> Result<()> {
        anyhow::bail!("{} can't share photos", self.name())
    }

    /// Whether [`upload`](Self::upload) works.
    fn can_upload(&self) -> bool {
        false
    }

    /// Adds a photo to the library, unless it's there already.
    fn upload(&self, photo: &Upload) -> Result<Uploaded> {
        anyhow::bail!("{} can't take {}", self.name(), photo.name)
    }

    /// Lets go of everything that waits for the network, for good.
    fn stop(&self) {}
}

/// Nothing works until the user or the network does something about it. Other
/// errors only concern the photo that was asked for.
#[derive(Debug)]
pub struct Trouble(pub String);

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Trouble {}

/// What the user can do to photos online. Each can be undone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Favorite(bool),
    /// Kept out of the service's own timeline: hidden or archived.
    Hidden(bool),
    /// In the service's trash, which it empties after a month or two.
    Trashed(bool),
    /// In an album of the user's.
    Album {
        id: String,
        inside: bool,
    },
}

impl Change {
    /// What undoes it.
    pub fn opposite(&self) -> Self {
        match self {
            Self::Favorite(on) => Self::Favorite(!on),
            Self::Hidden(on) => Self::Hidden(!on),
            Self::Trashed(on) => Self::Trashed(!on),
            Self::Album { id, inside } => Self::Album {
                id: id.clone(),
                inside: !inside,
            },
        }
    }
}

/// How far a change got.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The photos that are as the user wants them now.
    pub done: Vec<String>,
    /// Why the first of the others isn't.
    pub error: Option<anyhow::Error>,
}

/// What shows photos to anyone who has its address.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    /// What the service calls it.
    pub id: String,
    pub address: String,
}

impl fmt::Debug for Link {
    /// The address is a key to the photos, so it mustn't end up in a log.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Link").finish_non_exhaustive()
    }
}

/// A photo that isn't in a library yet.
#[derive(Clone, Debug, Default)]
pub struct Upload {
    pub file: PathBuf,
    /// What the service should call it.
    pub name: String,
    /// By the clock where it was taken, in milliseconds since 1970.
    pub taken: Option<i64>,
    /// The moving part, if it's a Live Photo.
    pub clip: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Uploaded {
    pub id: String,
    /// The library had the same file before.
    pub was_there: bool,
    /// Whether the clip went along.
    pub with_clip: bool,
}

/// An original from a library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub file: PathBuf,
    /// Unless the clip of a Live Photo stayed behind.
    pub whole: bool,
}

/// The checksum that a service gives for an original. Two files with the same
/// one are the same file, wherever they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Digest {
    Md5([u8; 16]),
    Sha1([u8; 20]),
}

impl Digest {
    /// What the catalog calls this kind of checksum.
    pub fn kind(&self) -> i64 {
        match self {
            Self::Md5(_) => 1,
            Self::Sha1(_) => 2,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Md5(bytes) => bytes,
            Self::Sha1(bytes) => bytes,
        }
    }
}

/// A photo as a service describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// Bytes of the original.
    pub size: u64,
    pub digest: Option<Digest>,
    /// By the clock where it was taken, in milliseconds since 1970.
    pub taken: Option<i64>,
    /// In milliseconds since 1970, UTC.
    pub uploaded: Option<i64>,
    pub width: u32,
    pub height: u32,
    /// How long it is, if it's a video. Zero if that's not known.
    pub seconds: Option<f64>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    /// In seconds.
    pub exposure: Option<f64>,
    pub aperture: Option<f64>,
    pub iso: Option<u32>,
    pub focal_length: Option<f64>,
    /// Latitude and longitude.
    pub position: Option<(f64, f64)>,
    pub favorite: bool,
    /// Kept out of the service's own timeline: hidden or archived.
    pub hidden: bool,
    /// In the service's trash.
    pub trashed: bool,
    /// The service made it smaller, so this isn't what was uploaded.
    pub reduced: bool,
}

/// What a photo can be a part of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// Put together by the user.
    #[default]
    Album,
    Person,
    Place,
    Thing,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Album, Self::Person, Self::Place, Self::Thing];

    /// What the catalog calls it.
    pub fn number(self) -> i64 {
        self as i64
    }

    pub fn from_number(number: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.number() == number)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Album {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    /// How many photos the service says it has.
    pub photos: u32,
}

/// What a service has found out about a photo by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    pub people: Vec<String>,
    pub place: Option<String>,
    /// The most certain first.
    pub things: Vec<String>,
}

/// What there's to say about a library after its photos have arrived.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    /// Everything there is has arrived, and is here. So there's nothing else, whatever
    /// was there before. If not, it's only what has changed.
    pub whole: bool,
    /// Photos that aren't there any more.
    pub gone: Vec<String>,
    /// Each with the photos in it.
    pub albums: Vec<(Album, Vec<String>)>,
    pub gone_albums: Vec<String>,
    /// Stands for the library as it is now.
    pub mark: String,
}

/// Lets threads sleep until they are told to stop.
#[derive(Default)]
pub struct Stop {
    stopped: Mutex<bool>,
    told: Condvar,
}

impl Stop {
    pub fn stop(&self) {
        *self.stopped.lock().unwrap() = true;
        self.told.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        *self.stopped.lock().unwrap()
    }

    /// Returns whether it's still worth going on.
    pub fn sleep(&self, time: Duration) -> bool {
        let stopped = self.stopped.lock().unwrap();
        let waited = self
            .told
            .wait_timeout_while(stopped, time, |stopped| !*stopped);
        !*waited.unwrap().0
    }
}

/// Tells what affects everything from what only affects one photo.
pub(crate) fn judge(error: anyhow::Error, service: &str) -> anyhow::Error {
    let trouble = match error.downcast_ref::<io::Error>() {
        Some(e) if session::is_sign_in_error(e) => Some(e.to_string()),
        Some(e) if http::http_status(e) == Some(401) => {
            Some(format!("{service} refuses the sign-in"))
        }
        Some(e) if e.kind() == io::ErrorKind::ConnectionAborted => {
            Some(format!("Can't reach {service}"))
        }
        _ => None,
    };
    trouble.map_or(error, |trouble| Trouble(trouble).into())
}

/// Changes photos a few at a time, with several requests on their way at once.
/// `send` returns the photos that the service refused.
pub(crate) fn in_batches(
    service: &str,
    ids: &[String],
    size: usize,
    send: impl Fn(&[String]) -> Result<HashSet<String>> + Sync,
) -> Outcome {
    /// They're paced all the same.
    const WORKERS: usize = 4;
    let batches = Mutex::new(ids.chunks(size));
    let outcome = Mutex::new(Outcome::default());
    let work = || {
        loop {
            let next = batches.lock().unwrap().next();
            let Some(batch) = next else { return };
            let result = send(batch).map_err(|error| judge(error, service));
            let mut outcome = outcome.lock().unwrap();
            match result {
                Ok(refused) => {
                    let done = batch.iter().filter(|id| !refused.contains(*id));
                    outcome.done.extend(done.cloned());
                    if !refused.is_empty() && outcome.error.is_none() {
                        outcome.error = Some(anyhow!("{service} refused some of them"));
                    }
                }
                Err(error) => {
                    // The others would fail in the same way.
                    if error.is::<Trouble>() {
                        *batches.lock().unwrap() = [].chunks(1);
                    }
                    outcome.error.get_or_insert(error);
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(ids.len().div_ceil(size)) {
            scope.spawn(work);
        }
    });
    outcome.into_inner().unwrap()
}

/// Reads the rest of a file into a checksum.
pub(crate) fn sum<D: md5::Digest>(file: &mut std::fs::File) -> std::io::Result<D> {
    let (mut sum, mut buffer) = (D::new(), vec![0; 1 << 18]);
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(sum),
            count => sum.update(&buffer[..count]),
        }
    }
}

/// Anyone could have made these files, so keeps texts short and printable.
pub(crate) fn tidy(text: &str) -> Option<String> {
    let text: String = text.chars().filter(|c| !c.is_control()).take(200).collect();
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

/// Reads a place such as "+37.8000-122.4000+012.3/"
pub fn iso_6709(text: &str) -> Option<(f64, f64)> {
    let mut starts = text
        .char_indices()
        .filter(|(_, c)| matches!(c, '+' | '-' | '/'))
        .map(|(i, _)| i)
        .chain([text.len()]);
    let (first, second, end) = (starts.next()?, starts.next()?, starts.next()?);
    let latitude: f64 = text[first..second].parse().ok()?;
    let longitude: f64 = text[second..end].parse().ok()?;
    // Cameras write 0, 0 when they don't know.
    let known = latitude.abs() <= 90.0 && longitude.abs() <= 180.0;
    (known && (latitude, longitude) != (0.0, 0.0)).then_some((latitude, longitude))
}

/// Many cameras repeat their maker's name in the model.
pub(crate) fn camera(make: Option<String>, model: Option<String>) -> Option<String> {
    let (Some(make), Some(model)) = (&make, &model) else {
        return make.or(model);
    };
    let brand = make.split_whitespace().next()?.to_lowercase();
    Some(match model.to_lowercase().starts_with(&brand) {
        true => model.clone(),
        false => format!("{make} {model}"),
    })
}

/// Writes what comes in to a file, from its start. Returns its size and checksum.
pub(crate) fn receive<D: md5::Digest>(
    mut from: impl Read,
    file: &mut std::fs::File,
    on_its_way: &OnItsWay,
) -> io::Result<(u64, D)> {
    use std::io::{Seek, Write};
    file.set_len(0)?;
    file.rewind()?;
    let (mut size, mut sum) = (0, D::new());
    let mut buffer = vec![0; 1 << 16];
    loop {
        let count = from.read(&mut buffer)?;
        if count == 0 {
            return Ok((size, sum));
        }
        file.write_all(&buffer[..count])?;
        sum.update(&buffer[..count]);
        size += count as u64;
        if !on_its_way(size) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
    }
}

/// A name for a file that a service calls so. Never leads out of a folder.
pub(crate) fn safe_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':') {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Long enough for any camera, and short enough for any drive.
    let name = name.trim().trim_start_matches('.');
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.len() <= 8 => (stem, Some(extension)),
        _ => (name, None),
    };
    let mut short: String = stem.chars().take(100).collect();
    if short.is_empty() {
        short.push_str("photo");
    }
    match extension {
        Some(extension) => format!("{short}.{extension}"),
        None => short,
    }
}

/// A file that is still coming in, next to where it will be.
pub(crate) fn partial(folder: &Path) -> std::io::Result<NamedTempFile> {
    tempfile::Builder::new().prefix(".pica").tempfile_in(folder)
}

/// The moving part of a Live Photo, and what its name ends with.
pub(crate) type Clip = (NamedTempFile, String);

/// Moves a finished file into a folder. If its name is taken, it gets a number.
/// A clip gets the same name, because that's what ties the two together.
pub(crate) fn keep(
    file: NamedTempFile,
    clip: Option<Clip>,
    folder: &Path,
    name: &str,
) -> Result<PathBuf> {
    file.as_file().sync_all()?;
    let name = safe_name(name);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, format!(".{extension}")),
        None => (&*name, String::new()),
    };
    let mut file = file;
    for number in 1..10_000 {
        let path = match number {
            1 => folder.join(&name),
            n => folder.join(format!("{stem} ({n}){extension}")),
        };
        let beside = clip.as_ref().map(|(_, end)| path.with_extension(end));
        if beside.as_ref().is_some_and(|beside| beside.exists()) {
            continue;
        }
        match file.persist_noclobber(&path) {
            Ok(_) => {
                if let (Some((clip, _)), Some(beside)) = (clip, beside) {
                    clip.as_file().sync_all()?;
                    clip.persist_noclobber(beside)?;
                }
                return Ok(path);
            }
            Err(taken) if taken.error.kind() == std::io::ErrorKind::AlreadyExists => {
                file = taken.file;
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    anyhow::bail!("too many files are called {name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_their_folder() {
        assert_eq!(safe_name("IMG_1.HEIC"), "IMG_1.HEIC");
        assert_eq!(safe_name("../../etc/x.jpg"), "_.._etc_x.jpg");
        assert_eq!(safe_name(".hidden"), "hidden");
        assert_eq!(safe_name(" \n"), "_");
        assert_eq!(safe_name("..."), "photo");
        let long = safe_name(&format!("{}.jpeg", "é".repeat(400)));
        assert_eq!(long.chars().count(), 105);
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let folder = tempfile::tempdir().unwrap();
        let save = |text: &str| {
            let file = tempfile::NamedTempFile::new_in(folder.path()).unwrap();
            std::fs::write(file.path(), text).unwrap();
            keep(file, None, folder.path(), "a.jpg").unwrap()
        };
        let paths = [save("one"), save("two"), save("three")];
        let names = paths
            .each_ref()
            .map(|p| p.file_name().unwrap().to_str().unwrap());
        assert_eq!(names, ["a.jpg", "a (2).jpg", "a (3).jpg"]);
        assert_eq!(std::fs::read_to_string(&paths[1]).unwrap(), "two");

        // A Live Photo stays together.
        std::fs::write(folder.path().join("b.mov"), "someone else's").unwrap();
        let [photo, clip] = [(); 2].map(|()| partial(folder.path()).unwrap());
        let path = keep(photo, Some((clip, "mov".into())), folder.path(), "b.jpg").unwrap();
        assert_eq!(path, folder.path().join("b (2).jpg"));
        assert!(folder.path().join("b (2).mov").exists());
    }
}
