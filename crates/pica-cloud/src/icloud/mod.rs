//! iCloud Photos.
//!
//! Apple has no interface for this, so it talks to the one that icloud.com uses. How
//! that works comes from `icloudpd`, `pyicloud`, `kei` and rclone, which are under the
//! MIT license in `LICENSE-others`. It isn't meant for others, so it can stop working
//! any day.

mod api;
mod mirror;
mod records;
mod sign_in;

use crate::{
    Arrived, Change, Listing, OnItsWay, Outcome, Saved, Service, Size, Upload, Uploaded,
    in_batches, keep, partial,
    session::Session,
    store::{Memory, Store, kept},
};
use anyhow::{Context, Result, ensure};
use api::Api;
use mirror::Mirror;
use records::{ALBUM, ASSET, INSIDE, Links, MASTER};
use serde_json::{Value, json};
use sign_in::WebSignIn;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const NAME: &str = "iCloud Photos";
/// One for each account that can be connected, and what its sign-in is called in the
/// Keychain.
const DOORS: [(&str, &str); 4] = [
    ("icloud", NAME),
    ("icloud-2", "iCloud Photos 2"),
    ("icloud-3", "iCloud Photos 3"),
    ("icloud-4", "iCloud Photos 4"),
];
/// What looks sharp in the grid. The next size that iCloud has is many times larger.
const PREVIEW: u32 = 300;
/// Links work a little longer than this.
const LIFE: Duration = Duration::from_secs(20 * 60);
/// As many photos get their links at once, because whoever wants to see one goes on to
/// those next to it.
const NEAR: usize = 80;
/// As many links are kept.
const MOST: usize = 2000;
/// As many records change at once.
const BATCH: usize = 100;
/// How often a photo is tried that another device may have changed just before.
const TRIES: u32 = 3;

pub struct ICloud {
    door: &'static str,
    api: Api,
    store: Arc<dyn Store>,
    /// Where the list is, and whose it is.
    notes: Mutex<Option<(PathBuf, String)>>,
    links: Mutex<HashMap<String, Links>>,
    /// One at a time, because what the first one gets is often enough for the others.
    asking: Mutex<()>,
}

impl ICloud {
    /// As many as there can be accounts. Nobody is signed in to most of them.
    pub fn accounts() -> impl Iterator<Item = Self> {
        DOORS
            .into_iter()
            .map(|(door, item)| Self::new(door, kept(item)))
    }

    /// Keeps the sign-in in memory only.
    pub fn forgetful() -> Self {
        Self::new(DOORS[0].0, Arc::<Memory>::default())
    }

    fn new(door: &'static str, store: Arc<dyn Store>) -> Self {
        let account = Arc::default();
        let sign_in = WebSignIn {
            store: store.clone(),
            account: Arc::clone(&account),
        };
        Self {
            door,
            api: Api::new(Session::new(sign_in), account),
            store,
            notes: Mutex::default(),
            links: Mutex::default(),
            asking: Mutex::default(),
        }
    }

    /// Starts over, perhaps with another account.
    fn reset(&self) {
        self.api.session.reset();
        *self.notes.lock().unwrap() = None;
        self.links.lock().unwrap().clear();
    }

    /// The list as it was last time.
    fn mirror(&self) -> Result<Mirror> {
        let notes = self.notes.lock().unwrap().clone();
        let (path, owner) = notes.context("the list isn't here yet")?;
        Mirror::open(&path, &owner)
    }

    /// Links to a photo. Those near it get theirs along the way.
    fn links(&self, id: &str, urgent: bool) -> Result<Links> {
        let known = || {
            let links = self.links.lock().unwrap();
            let links = links.get(id).filter(|links| links.until > Instant::now());
            links.cloned()
        };
        if let Some(links) = known() {
            return Ok(links);
        }
        let _asking = self.asking.lock().unwrap();
        if let Some(links) = known() {
            return Ok(links);
        }
        let mirror = self.mirror()?;
        let (zone, _) = mirror::split(id);
        let around = mirror.around(id, NEAR)?;
        let full_name = |name: &str| mirror::id(zone, name);
        let around: Vec<_> = {
            let now = Instant::now();
            let links = self.links.lock().unwrap();
            let is_missing = |name: &str| {
                let links = links.get(&full_name(name));
                links.is_none_or(|links| links.until <= now)
            };
            around
                .into_iter()
                .filter(|pair| is_missing(&pair.asset))
                .collect()
        };
        let zone = mirror
            .zone(zone)?
            .context("this library isn't shared any more")?;
        // Several photos can have the same master.
        let names = around.iter().flat_map(|pair| [&*pair.asset, &*pair.master]);
        let names: HashSet<&str> = names.collect();
        let names: Vec<&str> = names.into_iter().collect();
        let found = self.api.links(&zone, &names, urgent)?;
        let of = |name: &str, kind: &str| {
            let mut found = found.iter();
            found.find(|record| record["recordName"] == *name && record["recordType"] == *kind)
        };
        let mut links = self.links.lock().unwrap();
        for pair in &around {
            if let (Some(asset), Some(master)) = (of(&pair.asset, ASSET), of(&pair.master, MASTER))
            {
                let new = Links::new(asset, master, LIFE);
                links.insert(full_name(&pair.asset), new);
            }
        }
        if links.len() > MOST {
            let mut ends: Vec<Instant> = links.values().map(|links| links.until).collect();
            ends.sort();
            let middle = ends[ends.len() / 2];
            links.retain(|other, links| links.until > middle || other == id);
        }
        let found = links.get(id).cloned();
        found.context("this isn't in iCloud Photos any more")
    }

    /// Does something with links to a photo, and once more with new ones if they have
    /// stopped working.
    fn with_links<T>(
        &self,
        id: &str,
        urgent: bool,
        mut get: impl FnMut(&Links) -> Result<T>,
    ) -> Result<T> {
        let tried = get(&self.links(id, urgent)?);
        let is_over = |error: &anyhow::Error| {
            let io = error.downcast_ref::<std::io::Error>();
            matches!(io.and_then(crate::http::http_status), Some(403 | 404 | 410))
        };
        match tried {
            Err(error) if is_over(&error) => {
                self.links.lock().unwrap().remove(id);
                get(&self.links(id, urgent)?)
            }
            done => done,
        }
    }

    fn fetch_clip(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<NamedTempFile> {
        let mut file = partial(folder)?;
        self.with_links(id, true, |links| {
            let clip = links.clip.as_ref().context("iCloud has no clip for it")?;
            self.api.fetch(clip, file.as_file_mut(), on_its_way)
        })?;
        Ok(file)
    }

    /// Asks for one change to several photos. Returns those that iCloud refused.
    fn send(&self, change: &Change, ids: &[String]) -> Result<HashSet<String>> {
        let album = match change {
            Change::Album { id, .. } => Some(id),
            _ => None,
        };
        // Others would see it, too.
        ensure!(
            ids.iter().chain(album).all(|id| is_own(id)),
            "Pica doesn't change a Shared Library"
        );
        // It's all of them or none, so one that can't be changed mustn't stop the others.
        if ids.len() > 1 && self.change_all(change, ids)? {
            return Ok(HashSet::new());
        }
        let mut refused = HashSet::new();
        for id in ids {
            let mut is_done = false;
            for _ in 0..TRIES {
                is_done = is_done || self.change_all(change, std::slice::from_ref(id))?;
            }
            refused.extend((!is_done).then(|| id.clone()));
        }
        Ok(refused)
    }

    /// Returns whether all of them are as they should be. If not, none has changed: one
    /// of them may be gone, or another device was faster.
    fn change_all(&self, change: &Change, ids: &[String]) -> Result<bool> {
        let operations = match change {
            Change::Favorite(on) => self.set("isFavorite", *on, ids)?,
            Change::Hidden(on) => self.set("isHidden", *on, ids)?,
            Change::Trashed(on) => self.set("isDeleted", *on, ids)?,
            Change::Album { id, inside: true } => {
                ids.iter().map(|photo| put_inside(photo, id)).collect()
            }
            Change::Album { id, inside: false } => {
                let inside = self.take_out(ids, id)?;
                if inside.is_empty() {
                    return Ok(true);
                }
                inside
            }
        };
        if operations.len() < ids.len() && !matches!(change, Change::Album { .. }) {
            return Ok(false);
        }
        match self.api.modify(&operations) {
            Ok(records) => Ok(records.iter().all(|record| is_done(record, change))),
            Err(error) => match error.downcast_ref().and_then(crate::http::http_status) {
                Some(400 | 404 | 409 | 412) => Ok(false),
                _ => Err(error),
            },
        }
    }

    /// What sets something in the latest version of these photos.
    fn set(&self, field: &str, on: bool, ids: &[String]) -> Result<Vec<Value>> {
        let names: Vec<&str> = ids.iter().map(|id| &**id).collect();
        let latest = self.api.versions(&names)?;
        let change = |record: &Value| {
            json!({"operationType": "update", "record": {
                "recordName": record["recordName"],
                "recordType": ASSET,
                "recordChangeTag": record["recordChangeTag"],
                "fields": {field: {"value": i64::from(on)}},
            }})
        };
        let photos = latest.iter().filter(|record| record["recordType"] == ASSET);
        Ok(photos.map(change).collect())
    }

    /// What takes photos out of an album, for those that are in it. That's the only thing
    /// here that deletes a record: one that says which photo is in which album. Nothing is
    /// lost with it, because putting the photo in again makes the same one.
    fn take_out(&self, ids: &[String], album: &str) -> Result<Vec<Value>> {
        let names: Vec<String> = ids.iter().map(|id| records::inside(id, album)).collect();
        let latest = self
            .api
            .versions(&names.iter().map(|name| &**name).collect::<Vec<_>>())?;
        let change = |record: &Value| {
            json!({"operationType": "delete", "record": {
                "recordName": record["recordName"],
                "recordType": INSIDE,
                "recordChangeTag": record["recordChangeTag"],
            }})
        };
        let relations = latest
            .iter()
            .filter(|record| record["recordType"] == INSIDE);
        Ok(relations.map(change).collect())
    }
}

fn is_own(id: &str) -> bool {
    mirror::split(id).0 == api::OWN
}

fn put_inside(photo: &str, album: &str) -> Value {
    json!({"operationType": "create", "record": {
        "recordName": records::inside(photo, album),
        "recordType": INSIDE,
        "fields": {
            "itemId": {"value": photo},
            "containerId": {"value": album},
            "position": {"value": 1024},
        },
    }})
}

/// Whether a record is as it should be after a change.
fn is_done(record: &Value, change: &Change) -> bool {
    let reason = record["reason"].as_str().unwrap_or_default();
    match (record["serverErrorCode"].as_str(), change) {
        (None, _) => true,
        // It was there before, or is gone already.
        (Some("CONFLICT" | "EXISTS"), Change::Album { inside: true, .. }) => true,
        (Some(_), Change::Album { inside: true, .. }) => reason.contains("already exists"),
        (Some("NOT_FOUND" | "UNKNOWN_ITEM"), Change::Album { inside: false, .. }) => true,
        _ => false,
    }
}

fn judge(error: anyhow::Error) -> anyhow::Error {
    crate::judge(error, NAME)
}

impl Service for ICloud {
    fn id(&self) -> &'static str {
        "icloud"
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
        let owner = sign_in::finish(code, &self.store, &self.api.stop)?;
        self.reset();
        Ok(owner)
    }

    fn sign_out(&self) -> Result<()> {
        self.reset();
        Ok(self.store.forget()?)
    }

    fn unlock(&self, tell: &dyn Fn(&str)) -> Result<()> {
        self.reset();
        match self.api.zones() {
            Err(error) if api::is_locked(&error) => {
                let unlocked = sign_in::unlock(&*self.store, &self.api.stop, tell);
                self.reset();
                unlocked.map_err(judge)
            }
            // Connecting tells what else is wrong.
            _ => Ok(()),
        }
    }

    fn connect(&self) -> Result<String> {
        self.reset();
        self.api.zones().map_err(judge)?;
        Ok(self.api.account()?.owner)
    }

    fn list(&self, notes: &Path, since: Option<&str>, arrived: &mut Arrived) -> Result<Listing> {
        let owner = match self.api.account() {
            Ok(account) => account.owner,
            Err(_) => self.connect()?,
        };
        let path = notes.join(format!("{}.sqlite3", self.door));
        let mut mirror = Mirror::open(&path, &owner)?;
        *self.notes.lock().unwrap() = Some((path, owner));
        mirror.update(&self.api, since, arrived).map_err(judge)
    }

    fn picture(&self, id: &str, size: Size, urgent: bool) -> Result<Vec<u8>> {
        let (longest, every) = match size {
            Size::Small => (PREVIEW, false),
            Size::Screen(longest) => (longest, false),
            Size::Full(longest) => (longest, true),
        };
        let picture = self.with_links(id, urgent, |links| {
            let link = links.picture(longest, every);
            self.api
                .picture(link.context("iCloud has no picture of it yet")?)
        });
        picture.map_err(judge)
    }

    fn download(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<Saved> {
        let (_, master) = self
            .mirror()?
            .find(id)?
            .context("this isn't in iCloud any more")?;
        let mut file = partial(folder)?;
        let fetched = self.with_links(id, true, |links| {
            let original = links.original.as_ref();
            let original = original.context("iCloud doesn't have the original yet")?;
            self.api.fetch(original, file.as_file_mut(), on_its_way)
        });
        fetched
            .map_err(judge)
            .with_context(|| master.name.clone())?;
        let clip = match master.moves {
            true => Some(self.fetch_clip(id, folder, on_its_way).map_err(judge)?),
            false => None,
        };
        let clip = clip.map(|clip| (clip, "mov".into()));
        let file = keep(file, clip, folder, &master.name)?;
        Ok(Saved { file, whole: true })
    }

    fn moves(&self, id: &str) -> bool {
        let found = self.mirror().and_then(|mirror| mirror.find(id));
        found.is_ok_and(|found| found.is_some_and(|(_, master)| master.moves))
    }

    fn clip(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<PathBuf> {
        let file = self.fetch_clip(id, folder, on_its_way).map_err(judge)?;
        keep(file, None, folder, "clip.mov")
    }

    fn can(&self, _: &Change) -> bool {
        true
    }

    fn change(&self, change: &Change, ids: &[String]) -> Outcome {
        in_batches(NAME, ids, BATCH, |batch| self.send(change, batch))
    }

    fn new_album(&self, name: &str, ids: &[String]) -> Result<(String, Outcome)> {
        use base64::{Engine, prelude::BASE64_STANDARD};
        let id = sign_in::uuid()?.to_uppercase();
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
        let album = json!({"operationType": "create", "record": {
            "recordName": id,
            "recordType": ALBUM,
            "fields": {
                "albumNameEnc": {"type": "ENCRYPTED_BYTES", "value": BASE64_STANDARD.encode(name)},
                "albumType": {"value": 0},
                "isDeleted": {"value": 0},
                "isExpunged": {"value": 0},
                "position": {"value": now.as_millis() as u64},
                "sortType": {"value": 1},
                "sortAscending": {"value": 1},
            },
        }});
        let made = self.api.modify(&[album]).map_err(judge)?;
        // If it was asked twice, it's there already.
        let inside = Change::Album {
            id: id.clone(),
            inside: true,
        };
        let is_there = made.iter().all(|record| is_done(record, &inside));
        ensure!(is_there, "iCloud Photos didn't make the album");
        let outcome = match ids {
            [] => Outcome::default(),
            ids => self.change(&inside, ids),
        };
        Ok((id, outcome))
    }

    fn page(&self, id: &str) -> Result<String> {
        let (zone, name) = mirror::split(id);
        // The user's own library, or one that's shared with them.
        let zone = if zone == api::OWN { "pz" } else { "sz" };
        let name: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        Ok(format!("{}#/i,{zone},{name}", sign_in::PAGE))
    }

    fn can_upload(&self) -> bool {
        true
    }

    fn upload(&self, photo: &Upload) -> Result<Uploaded> {
        let name = crate::safe_name(&photo.name);
        let sent = self
            .api
            .upload(&photo.file, &name, &jiff::tz::TimeZone::system());
        let (id, was_there) = sent.map_err(judge)?;
        // Nobody knows how to tell iCloud that a clip belongs to a photo.
        Ok(Uploaded {
            id,
            was_there,
            with_clip: false,
        })
    }

    fn stop(&self) {
        self.api.stop.stop();
    }
}
