//! Amazon Photos.
//!
//! This comes from an earlier project, which found out how the desktop app
//! talks to its service. The sign-in is the desktop app's.
//!
//! A link that anyone can open shows what's in a container of its own, as on Amazon's
//! site. It shows nothing once that's empty, and so nothing has to be deleted.

mod api;
mod mirror;
mod nodes;
mod sign_in;

use crate::{
    About, Album, Answers, Arrived, Change, Clip, Digest, Kind, Link, Listing, OnItsWay, Outcome,
    Saved, Service, Size, Upload, Uploaded, in_batches, keep, partial,
    session::{Secret, Session},
};
use anyhow::{Context, Result, ensure};
use api::{Api, FileToSend};
use md5::{Digest as _, Md5};
use mirror::Mirror;
use reqwest::Method;
use serde_json::{Value, json};
use sign_in::AppSignIn;
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tempfile::NamedTempFile;

const NAME: &str = "Amazon Photos";
/// Sizes that the service keeps ready. It makes others from the original each time.
const READY: [u32; 3] = [600, 1024, 2048];
/// As many as the service gives at once.
const PAGE: usize = 200;
/// Beyond this, what a search finds has little to do with it.
const FOUND: usize = 600;
/// The most that one change of an album or link can be about.
const ALBUM_BATCH: usize = 25;
/// The service takes nothing larger in one go.
const MAX_UPLOAD: u64 = 100 << 20;

pub struct Amazon {
    api: Api,
    owner: Mutex<Option<String>>,
    /// Where the list is, and whose.
    notes: Mutex<Option<(PathBuf, String)>>,
}

impl Default for Amazon {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let read = sign_in::from_keychain;
        #[cfg(not(target_os = "macos"))]
        let read = |_| Err(crate::session::SignInError(sign_in::NOT_SIGNED_IN.into()).into());
        Self::with_token(read)
    }
}

impl Amazon {
    /// Signs in with a refresh token that comes from somewhere else. It's told
    /// whether Amazon has just refused the one from before.
    pub fn with_token(read: impl Fn(bool) -> io::Result<Secret> + Send + Sync + 'static) -> Self {
        Self {
            api: Api::new(Session::new(AppSignIn(Box::new(read)))),
            owner: Mutex::default(),
            notes: Mutex::default(),
        }
    }

    fn owner(&self) -> Result<String> {
        if let Some(owner) = &*self.owner.lock().unwrap() {
            return Ok(owner.clone());
        }
        let owner = self.api.owner()?;
        *self.owner.lock().unwrap() = Some(owner.clone());
        Ok(owner)
    }

    /// What the last list says about a photo.
    fn node(&self, id: &str) -> Result<Option<Value>> {
        let notes = self.notes.lock().unwrap().clone();
        let (path, owner) = notes.context("the list isn't here yet")?;
        Mirror::open(&path, &owner)?.find(id)
    }

    /// Saves an original that has this name and checksum or size. What's returned is still
    /// called something else.
    fn fetch(
        &self,
        (id, name): (&str, &str),
        what: (Option<Digest>, Option<u64>),
        folder: &Path,
        on_its_way: &OnItsWay,
    ) -> Result<NamedTempFile> {
        let owner = self.owner().map_err(judge)?;
        let mut file = partial(folder)?;
        let done = self
            .api
            .original(id, &owner, file.as_file_mut(), on_its_way);
        let (got, sum) = done.map_err(judge)?;
        let whole = match what {
            (Some(Digest::Md5(md5)), _) => md5 == sum,
            (_, size) => size.is_none_or(|size| got == size),
        };
        ensure!(whole, "{name} arrived damaged");
        Ok(file)
    }

    /// The same for the clip of a Live Photo, which is something of its own.
    fn fetch_clip(
        &self,
        (id, name): (&str, &str),
        folder: &Path,
        on_its_way: &OnItsWay,
    ) -> Result<Clip> {
        let only = [("filters", "kind:ASSET AND status:AVAILABLE")];
        let parts = self.api.ask(&["nodes", id, "children"], &only, true);
        let parts = parts.map_err(judge)?;
        let mut parts = parts["data"].as_array().into_iter().flatten();
        let clip = parts.find_map(nodes::clip);
        let (clip, end, digest, size) =
            clip.with_context(|| format!("{name} has no clip any more"))?;
        let file = self.fetch((clip, name), (digest, size), folder, on_its_way)?;
        Ok((file, end))
    }

    /// Puts photos in what a link shows.
    fn fill_share(&self, link: &str, ids: &[String]) -> Result<()> {
        ids.iter().try_for_each(|id| api::check_id(id))?;
        let owner = self.owner()?;
        let outcome = in_batches(NAME, ids, ALBUM_BATCH, |batch| {
            let all: Vec<_> = batch.iter().map(|id| format!("{owner}:{id}")).collect();
            let body = json!({"op": "add", "value": all});
            let path = ["nodes", link, "children"];
            let answer = self.api.tell(Method::PATCH, &path, &[], Some(body))?;
            let refused = answer["errorMap"].as_object();
            ensure!(
                refused.is_none_or(|map| map.is_empty()),
                "{NAME} doesn't share some of these"
            );
            Ok(HashSet::new())
        });
        outcome.error.map_or(Ok(()), Err)
    }

    /// Takes everything out of what a link shows, makes sure of that, and moves what's
    /// left to the trash.
    fn end_share(&self, link: &str) -> Result<()> {
        api::check_id(link)?;
        let found = match self.api.ask(&["nodes", link], &[], true) {
            // The user was quicker, on Amazon's site.
            Err(error) if is_gone(&error) => return Ok(()),
            found => found?,
        };
        // What it is decides what happens to what's in there.
        ensure!(found["kind"] == api::SHARE, "{NAME} has no such link");
        let (path, limit) = (["nodes", link, "children"], ALBUM_BATCH.to_string());
        let (mut out, mut patience) = (HashSet::new(), 12);
        loop {
            let inside = self.api.ask(&path, &[("limit", &limit)], true)?;
            let inside = inside["data"].as_array().context("unexpected list")?;
            let inside = inside.iter().filter_map(|node| {
                let (id, owner) = (node["id"].as_str()?, node["ownerId"].as_str());
                Some(owner.map_or(id.to_owned(), |owner| format!("{owner}:{id}")))
            });
            let inside: Vec<String> = inside.collect();
            if inside.is_empty() {
                break;
            }
            // It can take a moment until the list knows.
            if inside.iter().all(|id| out.contains(id)) {
                patience -= 1;
                ensure!(patience > 0, "{NAME} still shows these photos");
            }
            let body = json!({"op": "remove", "value": inside});
            self.api.tell(Method::PATCH, &path, &[], Some(body))?;
            out.extend(inside);
        }
        // Only this, and nothing that could be in there after all.
        let only = [("recurse", "false")];
        self.api.tell(Method::PUT, &["trash", link], &only, None)?;
        Ok(())
    }

    /// Asks for photos page by page, until there are enough.
    fn find(&self, query: &[(&str, &str)], most: usize, arrived: &mut Answers) -> Result<()> {
        let (mut left, mut seen) = (most, HashSet::new());
        let limit = PAGE.to_string();
        loop {
            let offset = seen.len().to_string();
            let page = [("limit", &*limit), ("offset", &offset)];
            let query = [query, &page, &COMMON].concat();
            let found = self.api.ask(&["search"], &query, true)?;
            let page = found["data"].as_array().context("unexpected list")?;
            let (before, mut ids) = (seen.len(), Vec::new());
            for node in page {
                let Some(id) = node["id"].as_str() else {
                    continue;
                };
                if seen.insert(id.to_owned()) && nodes::photo(node).is_some() {
                    ids.push(id.to_owned());
                }
            }
            ids.truncate(left);
            left -= ids.len();
            arrived(ids)?;
            if page.len() < PAGE || seen.len() == before || left == 0 {
                return Ok(());
            }
        }
    }
}

/// Asks for one change. Returns the photos that the service refused.
fn send(api: &Api, change: &Change, ids: &[String]) -> Result<HashSet<String>> {
    ids.iter().try_for_each(|id| api::check_id(id))?;
    let set = |what: &str, on: bool| {
        let body = json!({"settings": {what: on}});
        api.tell(Method::PATCH, &["nodes", &ids[0]], &[], Some(body))
    };
    let answer = match change {
        Change::Favorite(on) => set("favorite", *on)?,
        Change::Hidden(on) => set("hidden", *on)?,
        Change::Trashed(true) => {
            let all = [("recurse", "true")];
            api.tell(Method::PUT, &["trash", &ids[0]], &all, None)?
        }
        Change::Trashed(false) => {
            api.tell(Method::POST, &["trash", &ids[0], "restore"], &[], None)?
        }
        Change::Album { id, inside } => {
            api::check_id(id)?;
            let op = if *inside { "add" } else { "remove" };
            let body = json!({"op": op, "value": ids});
            api.tell(Method::PATCH, &["nodes", id, "children"], &[], Some(body))?
        }
    };
    let refused = answer["errorMap"].as_object();
    Ok(refused
        .into_iter()
        .flat_map(|map| map.keys().cloned())
        .collect())
}

/// "2024-05-01T10:00:00.123Z". The service writes local time and says it's UTC.
fn date(millis: i64) -> Option<String> {
    let at = jiff::Timestamp::from_millisecond(millis).ok()?;
    Some(at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

const COMMON: [(&str, &str); 3] = [
    ("asset", "ALL"),
    ("tempLink", "false"),
    ("searchContext", "customer"),
];

/// Whether something isn't there any more.
fn is_gone(error: &anyhow::Error) -> bool {
    let status = error.downcast_ref::<io::Error>();
    let status = status.and_then(crate::http::http_status);
    matches!(status, Some(404 | 410))
}

fn judge(error: anyhow::Error) -> anyhow::Error {
    crate::judge(error, NAME)
}

impl Service for Amazon {
    fn id(&self) -> &'static str {
        "amazon"
    }

    fn name(&self) -> &'static str {
        NAME
    }

    fn connect(&self) -> Result<String> {
        // Whoever is signed in to the app now.
        self.api.reset();
        *self.owner.lock().unwrap() = None;
        *self.notes.lock().unwrap() = None;
        self.owner().map_err(judge)
    }

    fn list(&self, notes: &Path, since: Option<&str>, arrived: &mut Arrived) -> Result<Listing> {
        let owner = self.owner().map_err(judge)?;
        let path = notes.join("amazon.sqlite3");
        let mut mirror = Mirror::open(&path, &owner)?;
        *self.notes.lock().unwrap() = Some((path, owner));
        mirror.update(&self.api, since, arrived).map_err(judge)
    }

    fn groups(&self) -> Result<Vec<Album>> {
        let query = [&[("filters", nodes::SEEN), ("limit", "1")], &COMMON[..]].concat();
        let found: Value = self.api.ask(&["search"], &query, false).map_err(judge)?;
        Ok(nodes::groups(&found))
    }

    fn members(&self, kind: Kind, id: &str) -> Result<Vec<String>> {
        let filter = nodes::filter(kind, id).context("albums come with the list")?;
        let order = "['contentProperties.contentDate DESC']";
        let query = [("filters", &*filter), ("sort", order)];
        let mut all = Vec::new();
        let found = self.find(&query, usize::MAX, &mut |ids| {
            all.extend(ids);
            Ok(())
        });
        found.map_err(judge).map(|_| all)
    }

    fn can_search(&self) -> bool {
        true
    }

    fn search(&self, words: &str, arrived: &mut Answers) -> Result<()> {
        // Without an order, the best come first.
        let query = [
            ("searchText", words),
            ("filters", nodes::SEEN),
            ("sort", ""),
        ];
        self.find(&query, FOUND, arrived).map_err(judge)
    }

    fn about(&self, id: &str) -> Result<About> {
        api::check_id(id)?;
        let found = self.api.ask(&["nodes", id, "types", "all"], &[], true);
        Ok(nodes::about(&found.map_err(judge)?))
    }

    fn picture(&self, id: &str, size: Size, urgent: bool) -> Result<Vec<u8>> {
        let owner = self.owner().map_err(judge)?;
        let [small, medium, large] = READY;
        let size = match size {
            Size::Small => small,
            Size::Screen(size) if size <= medium => medium,
            Size::Screen(_) => large,
            Size::Full(size) => size.max(large),
        };
        self.api.picture(id, &owner, size, urgent).map_err(judge)
    }

    fn download(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<Saved> {
        api::check_id(id)?;
        let node = self.api.ask(&["nodes", id], &[], true).map_err(judge)?;
        let photo = nodes::photo(&node).filter(|photo| photo.id == id);
        let photo = photo.context("this isn't a photo any more")?;
        let called = (id, &*photo.name);
        let clip = match nodes::moves(&node) {
            true => Some(self.fetch_clip(called, folder, on_its_way)?),
            false => None,
        };
        let what = (photo.digest, Some(photo.size));
        let file = self.fetch(called, what, folder, on_its_way)?;
        let file = keep(file, clip, folder, &photo.name)?;
        Ok(Saved { file, whole: true })
    }

    fn moves(&self, id: &str) -> bool {
        let node = self.node(id).ok().flatten();
        node.is_some_and(|node| nodes::moves(&node))
    }

    fn clip(&self, id: &str, folder: &Path, on_its_way: &OnItsWay) -> Result<PathBuf> {
        api::check_id(id)?;
        let (file, end) = self.fetch_clip((id, "the photo"), folder, on_its_way)?;
        keep(file, None, folder, &format!("clip.{end}"))
    }

    fn can(&self, _: &Change) -> bool {
        true
    }

    fn change(&self, change: &Change, ids: &[String]) -> Outcome {
        let size = match change {
            Change::Album { .. } => ALBUM_BATCH,
            _ => 1,
        };
        in_batches(NAME, ids, size, |batch| send(&self.api, change, batch))
    }

    fn new_album(&self, name: &str, ids: &[String]) -> Result<(String, Outcome)> {
        let id = self.api.new_album(name).map_err(judge)?;
        let inside = Change::Album {
            id: id.clone(),
            inside: true,
        };
        Ok((id, self.change(&inside, ids)))
    }

    fn page(&self, id: &str) -> Result<String> {
        api::check_id(id)?;
        let site = self.api.site().map_err(judge)?;
        Ok(format!("{site}/all/gallery/{id}"))
    }

    fn can_share(&self) -> bool {
        true
    }

    fn share(&self, name: &str, ids: &[String]) -> Result<Link> {
        let (id, address) = self.api.new_share(name).map_err(judge)?;
        if let Err(error) = self.fill_share(&id, ids) {
            // Nobody has the address, so it's only to keep things tidy.
            let _ = self.end_share(&id);
            return Err(judge(error));
        }
        Ok(Link { id, address })
    }

    fn set_shared(&self, link: &str, ids: &[String], on: bool) -> Result<()> {
        if !on {
            return self.end_share(link).map_err(judge);
        }
        api::check_id(link)?;
        let back = ["trash", link, "restore"];
        let restored = self.api.tell(Method::POST, &back, &[], None);
        match restored.and_then(|_| self.fill_share(link, ids)) {
            Err(error) if is_gone(&error) => anyhow::bail!("This link is gone. Make a new one"),
            done => done.map_err(judge),
        }
    }

    fn can_upload(&self) -> bool {
        true
    }

    fn upload(&self, photo: &Upload) -> Result<Uploaded> {
        let mut file = std::fs::File::open(&photo.file)?;
        let size = file.metadata()?.len();
        ensure!(
            size <= MAX_UPLOAD,
            "Amazon Photos takes files of up to 100 MB here"
        );
        let sum: Md5 = crate::sum(&mut file)?;
        let file = FileToSend {
            path: &photo.file,
            size,
            md5: sum.finalize().into(),
        };
        let taken = photo.taken.and_then(date);
        let name = crate::safe_name(&photo.name);
        let sent = self.api.upload(&file, &name, taken.as_deref());
        let (id, was_there) = sent.map_err(judge)?;
        // Nobody knows how to tell the service that a clip belongs to a photo.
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
