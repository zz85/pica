//! Google Photos.
//!
//! Google closed its official interface to whole libraries in 2025, so this
//! talks to the one its Android app uses. How that works comes from xob0t's
//! `gotohp` and `google_photos_mobile_client`, which are under the MIT license
//! in `LICENSE-xob0t`. It isn't meant for others, so it can stop working any day.
//!
//! Those can also claim to be an old phone whose uploads are free. This doesn't:
//! uploads count towards the user's storage.

mod api;
mod items;
mod mirror;
mod phone;
mod sign_in;
mod wire;

use crate::{
    About, Album, Arrived, Change, Kind, Listing, OnItsWay, Outcome, Saved, Service, Size, Upload,
    Uploaded, in_batches, keep, motion, partial, session::Session,
};
use anyhow::{Context, Result, bail, ensure};
use api::{Api, ToSend};
use items::Entry;
use mirror::Mirror;
use sign_in::{PhoneSignIn, Store};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const NAME: &str = "Google Photos";
/// One for each account that can be connected, and what its sign-in is called in the
/// Keychain.
const DOORS: [(&str, &str); 8] = [
    ("google", NAME),
    ("google-2", "Google Photos 2"),
    ("google-3", "Google Photos 3"),
    ("google-4", "Google Photos 4"),
    ("google-5", "Google Photos 5"),
    ("google-6", "Google Photos 6"),
    ("google-7", "Google Photos 7"),
    ("google-8", "Google Photos 8"),
];
/// A size that looks sharp in the grid.
const PREVIEW: u32 = 600;
/// Google makes no picture that's larger than this on one side.
const LARGEST: u32 = 16_383;
/// Photos in one request to archive or trash them.
const BATCH: usize = 100;
/// Photos in one request to put them in an album.
const ALBUM_BATCH: usize = 500;

pub struct Google {
    door: &'static str,
    api: Api,
    store: Arc<dyn Store>,
    /// Where the list is, and whose it is.
    notes: Mutex<Option<(PathBuf, String)>>,
}

/// A sign-in that's forgotten with the program.
#[derive(Default)]
struct Memory(Mutex<Option<Zeroizing<String>>>);

impl Store for Memory {
    fn load(&self) -> std::io::Result<Option<Zeroizing<String>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, secret: &Zeroizing<String>) -> std::io::Result<()> {
        *self.0.lock().unwrap() = Some(secret.clone());
        Ok(())
    }

    fn has(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }

    fn forget(&self) -> std::io::Result<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

impl Google {
    /// As many as there can be accounts. Nobody is signed in to most of them.
    pub fn accounts() -> impl Iterator<Item = Self> {
        DOORS.into_iter().map(|(door, _item)| {
            #[cfg(target_os = "macos")]
            let store = Arc::new(sign_in::Keychain(_item));
            #[cfg(not(target_os = "macos"))]
            let store = Arc::<Memory>::default();
            Self::new(door, store)
        })
    }

    /// Keeps the sign-in in memory only, instead of the Keychain.
    pub fn forgetful() -> Self {
        Self::new(DOORS[0].0, Arc::<Memory>::default())
    }

    fn new(door: &'static str, store: Arc<dyn Store>) -> Self {
        Self {
            door,
            api: Api::new(Session::new(PhoneSignIn(store.clone()))),
            store,
            notes: Mutex::default(),
        }
    }

    /// The list as it was last time.
    fn mirror(&self) -> Result<Mirror> {
        let notes = self.notes.lock().unwrap().clone();
        let (path, owner) = notes.context("the list isn't here yet")?;
        Mirror::open(&path, &owner)
    }

    fn entry(&self, key: &str) -> Result<Entry> {
        let entry = self.mirror()?.find(key)?;
        entry.context("this isn't in Google Photos any more")
    }

    /// Photos of each place, with its name.
    fn places(&self) -> Result<BTreeMap<String, (String, Vec<String>)>> {
        let mut places: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
        self.mirror()?.each(|key, entry| {
            if let Some((id, name)) = &entry.place
                && !entry.copy
            {
                let place = places.entry(id.clone());
                let place = place.or_insert_with(|| (name.clone(), Vec::new()));
                place.1.push(items::id(key, &entry.twin));
            }
        })?;
        Ok(places)
    }

    /// Asks for one change to several photos.
    fn send(&self, change: &Change, ids: &[String]) -> Result<HashSet<String>> {
        let parts = ids.iter().map(|id| items::split(id));
        let parts: Option<Vec<_>> = parts.collect();
        let (keys, twins): (Vec<_>, Vec<_>) = parts.context("unexpected ID")?.into_iter().unzip();
        match change {
            Change::Favorite(on) => {
                for twin in twins {
                    self.api.favorite(twin, *on)?;
                }
            }
            Change::Hidden(on) => self.api.archive(&twins, *on)?,
            Change::Trashed(on) => self.api.trash(&twins, *on)?,
            Change::Album { id, inside: true } => {
                ensure!(items::is_key(id), "unexpected album");
                self.api.add_to_album(id, &keys)?;
            }
            Change::Album { .. } => bail!("Pica can't take photos out of Google's albums"),
        }
        Ok(HashSet::new())
    }

    /// Saves the clip of a Live Photo. Nothing if Google gave us none.
    fn fetch_clip(
        &self,
        link: Option<String>,
        folder: &Path,
        on_its_way: &OnItsWay,
    ) -> Result<Option<crate::Clip>> {
        let Some(link) = link else { return Ok(None) };
        let mut file = partial(folder)?;
        self.api
            .fetch(&link, file.as_file_mut(), on_its_way)
            .map_err(judge)?;
        let mut start = [0; 12];
        let mut read = std::fs::File::open(file.path())?;
        if read.read_exact(&mut start).is_err() || &start[4..8] != b"ftyp" {
            return Ok(None);
        }
        let end = if &start[8..12] == b"qt  " {
            "mov"
        } else {
            "mp4"
        };
        Ok(Some((file, end.into())))
    }
}

/// When a clock at this Mac's place showed this. For a photo that doesn't know
/// when it was taken, that's as close as it gets.
fn moment(clock: i64) -> Option<SystemTime> {
    let clock = jiff::Timestamp::from_millisecond(clock).ok()?;
    let clock = jiff::tz::TimeZone::UTC.to_datetime(clock);
    let at = clock.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
    let millis = u64::try_from(at.timestamp().as_millisecond()).ok()?;
    Some(UNIX_EPOCH + Duration::from_millis(millis))
}

fn judge(error: anyhow::Error) -> anyhow::Error {
    crate::judge(error, NAME)
}

impl Service for Google {
    fn id(&self) -> &'static str {
        "google"
    }

    fn name(&self) -> &'static str {
        NAME
    }

    fn door(&self) -> &'static str {
        self.door
    }

    fn sign_in_page(&self) -> Option<&'static str> {
        let missing = self.api.session.has_ended() || !self.store.has();
        missing.then_some(sign_in::PAGE)
    }

    fn sign_in(&self, code: &str) -> Result<String> {
        let owner = sign_in::finish(code, &*self.store, &self.api.stop)?;
        self.api.session.reset();
        Ok(owner)
    }

    fn sign_out(&self) -> Result<()> {
        self.api.session.reset();
        *self.notes.lock().unwrap() = None;
        Ok(self.store.forget()?)
    }

    fn connect(&self) -> Result<String> {
        self.api.session.reset();
        *self.notes.lock().unwrap() = None;
        let owner = sign_in::owner(&*self.store).map_err(|e| judge(e.into()))?;
        // No photo has this checksum, but the answer shows that we're let in.
        self.api.find(&[0; 20]).map_err(judge)?;
        Ok(owner)
    }

    fn list(&self, notes: &Path, arrived: &mut Arrived) -> Result<Listing> {
        let owner = sign_in::owner(&*self.store).map_err(|e| judge(e.into()))?;
        let path = notes.join(format!("{}.sqlite3", self.door));
        let mut mirror = Mirror::open(&path, &owner)?;
        *self.notes.lock().unwrap() = Some((path, owner));
        mirror.sync(&self.api, arrived).map_err(judge)?;

        let mut listing = Listing::default();
        // An album has copies of its photos, and the twin tells of which.
        let mut twins: HashMap<String, String> = HashMap::new();
        let mut inside: Vec<(String, String)> = Vec::new();
        mirror.each(|key, entry| {
            if let Some(album) = &entry.album {
                inside.push((album.clone(), entry.twin.clone()));
            }
            if !entry.copy {
                let item = entry.item(key);
                twins.insert(entry.twin, item.id.clone());
                listing.items.push(item);
            }
        })?;
        let mut members: HashMap<String, HashSet<&String>> = HashMap::new();
        for (album, twin) in inside {
            if let Some(id) = twins.get(&twin) {
                members.entry(album).or_default().insert(id);
            }
        }
        for album in mirror.albums()? {
            let keys = [Some(album.key.clone()), album.other];
            let ids = keys.into_iter().flatten().filter_map(|k| members.get(&k));
            let ids: HashSet<&String> = ids.flatten().copied().collect();
            // Google makes many things that it calls the same but doesn't fill.
            if ids.is_empty() {
                continue;
            }
            let ids: Vec<String> = ids.into_iter().cloned().collect();
            let about = Album {
                kind: Kind::Album,
                id: album.key,
                name: album.name,
                photos: ids.len() as u32,
            };
            listing.albums.push((about, ids));
        }
        Ok(listing)
    }

    fn groups(&self) -> Result<Vec<Album>> {
        let places = self.places()?.into_iter();
        let place = |(id, (name, photos)): (String, (String, Vec<String>))| Album {
            kind: Kind::Place,
            id,
            name,
            photos: photos.len() as u32,
        };
        Ok(places.map(place).collect())
    }

    fn members(&self, kind: Kind, id: &str) -> Result<Vec<String>> {
        ensure!(kind == Kind::Place, "Google Photos only tells us places");
        let place = self.places()?.remove(id);
        Ok(place.map(|(_, photos)| photos).unwrap_or_default())
    }

    fn about(&self, id: &str) -> Result<About> {
        let (key, _) = items::split(id).context("unexpected ID")?;
        Ok(About {
            place: self.entry(key)?.place.map(|(_, name)| name),
            ..About::default()
        })
    }

    fn picture(&self, id: &str, size: Size, urgent: bool) -> Result<Vec<u8>> {
        let (key, _) = items::split(id).context("unexpected ID")?;
        let size = match size {
            Size::Small => PREVIEW,
            Size::Screen(size) | Size::Full(size) => size.min(LARGEST),
        };
        self.api.picture(key, size, urgent).map_err(judge)
    }

    fn download(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<Saved> {
        let (key, _) = items::split(id).context("unexpected ID")?;
        let entry = self.entry(key)?;
        let item = entry.item(key);
        let (link, clip) = self.api.links(key).map_err(judge)?;
        let mut file = partial(folder)?;
        let got = self.api.fetch(&link, file.as_file_mut(), on_its_way);
        let (size, sum) = got.map_err(judge)?;
        let whole = match entry.digest() {
            // The checksum is of what was uploaded, and that's gone.
            _ if entry.reduced => size > 0,
            Some(sha1) => sha1 == sum,
            None => size == entry.size,
        };
        ensure!(whole, "{} arrived damaged", item.name);
        let clip = match entry.moves {
            true => self.fetch_clip(clip, folder, on_its_way)?,
            false => None,
        };
        let whole = !entry.moves || clip.is_some() || motion::inside(file.path())?.is_some();
        let file = keep(file, clip, folder, &item.name)?;
        Ok(Saved { file, whole })
    }

    fn moves(&self, id: &str) -> bool {
        let entry = items::split(id).map(|(key, _)| self.entry(key));
        entry.is_some_and(|entry| entry.is_ok_and(|entry| entry.moves))
    }

    fn clip(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<PathBuf> {
        let (key, _) = items::split(id).context("unexpected ID")?;
        let (_, clip) = self.api.links(key).map_err(judge)?;
        match self.fetch_clip(clip, folder, on_its_way)? {
            Some((file, end)) => keep(file, None, folder, &format!("clip.{end}")),
            None => Ok(self.download(id, folder, on_its_way)?.file),
        }
    }

    fn can(&self, change: &Change) -> bool {
        // Nobody has found out how the app takes a photo out of an album, and
        // trying could delete it.
        !matches!(change, Change::Album { inside: false, .. })
    }

    fn change(&self, change: &Change, ids: &[String]) -> Outcome {
        let size = match change {
            Change::Favorite(_) => 1,
            Change::Hidden(_) | Change::Trashed(_) => BATCH,
            Change::Album { .. } => ALBUM_BATCH,
        };
        in_batches(NAME, ids, size, |batch| self.send(change, batch))
    }

    fn new_album(&self, name: &str, ids: &[String]) -> Result<(String, Outcome)> {
        let (first, rest) = ids.split_at(ids.len().min(ALBUM_BATCH));
        let keys = first.iter().map(|id| Some(items::split(id)?.0));
        let keys: Option<Vec<&str>> = keys.collect();
        let made = self.api.new_album(name, &keys.context("unexpected ID")?);
        let id = made.map_err(judge)?;
        let inside = Change::Album {
            id: id.clone(),
            inside: true,
        };
        let mut outcome = self.change(&inside, rest);
        outcome.done.extend_from_slice(first);
        Ok((id, outcome))
    }

    fn can_upload(&self) -> bool {
        true
    }

    fn upload(&self, photo: &Upload) -> Result<Uploaded> {
        let still = ToSend::new(&photo.file)?;
        let known = self.api.find(still.sha1()).map_err(judge)?;
        if let Some(key) = known {
            return Ok(Uploaded {
                id: items::id(&key, &items::twin(still.sha1())),
                was_there: true,
                with_clip: false,
            });
        }
        let clip = photo.clip.as_deref().map(ToSend::new).transpose()?;
        let receipt = self.api.send_file(&still).map_err(judge)?;
        let clip = match &clip {
            Some(clip) => Some((clip, self.api.send_file(clip).map_err(judge)?)),
            None => None,
        };
        let changed = std::fs::metadata(&photo.file)?.modified()?;
        let about = api::About {
            name: &crate::safe_name(&photo.name),
            at: photo.taken.and_then(moment).unwrap_or(changed),
        };
        let clip = clip.as_ref().map(|(clip, receipt)| (*clip, &receipt[..]));
        let added = self.api.add(&about, (&still, &receipt), clip);
        let (key, twin) = added.map_err(judge)?;
        Ok(Uploaded {
            id: items::id(&key, &twin),
            was_there: false,
            with_clip: clip.is_some(),
        })
    }

    fn stop(&self) {
        self.api.stop.stop();
    }
}
