//! The second import pass: decodes photos and makes sharp thumbnails.
//!
//! Photos on screen come first. The rest of the library follows from new to old
//! when no folder is being scanned, because both would compete for the same
//! decoder. Photos in the cloud work the same way, with a preview from there.

use crate::{
    catalog::Stamp,
    cloud, edits,
    library::{Progress, Reach, Shared},
    log::{Line, Topic},
    marks::Mark,
    media, priority,
    stats::Measure,
    volumes,
};
use anyhow::{Context, Result, ensure};
use pica_cloud::{Digest, Size, Trouble};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Condvar, Mutex},
    time::Instant,
};

/// Macs decode HEIC in hardware, which is saturated by about this many.
pub const THREADS: usize = 4;
const REFILL: usize = 256;
/// Stop filling the disk with what nobody has asked for.
pub const SPARE: u64 = 2 << 30;

#[derive(Default)]
pub struct Queue {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    /// Edited, and still looking like before. First ones last.
    edited: Vec<u32>,
    /// On screen now. Most wanted last.
    wanted: Vec<u32>,
    /// The user wants suggestions about these. First ones last.
    asked: Vec<u32>,
    /// How many of them there were.
    asked_for: u32,
    /// Everything else. Newest last.
    backlog: Vec<u32>,
    busy: HashSet<u32>,
    /// Can't be read right now. Tried again when a drive or folder changes.
    skip: HashSet<u32>,
    paused: bool,
    refilling: bool,
    /// Nothing is left to do until something changes.
    finished: bool,
}

enum Job {
    Refill(HashSet<u32>),
    /// A photo, and whether someone is looking at it.
    Photo(u32, bool),
    Develop(u32),
}

impl Queue {
    pub fn want(&self, photos: &[u32]) {
        let mut state = self.state.lock().unwrap();
        state.wanted.clear();
        state.wanted.extend(photos.iter().rev());
        if !photos.is_empty() {
            self.ready.notify_all();
        }
    }

    /// Gets previews of photos that aren't on screen, or stops getting them if
    /// there are none in the list.
    pub fn ask(&self, photos: &[u32]) {
        let mut state = self.state.lock().unwrap();
        state.asked = photos.iter().rev().copied().collect();
        state.asked_for = photos.len() as u32;
        self.ready.notify_all();
    }

    /// How far that is.
    fn asked(&self) -> Option<Progress> {
        let state = self.state.lock().unwrap();
        let left = state.asked.len() as u32;
        (left > 0).then(|| Progress {
            name: String::new(),
            done: state.asked_for - left,
            total: state.asked_for,
            failed: 0,
        })
    }

    /// Gives photos new thumbnails after their edit has changed.
    pub fn develop(&self, photos: &[u32]) {
        let mut state = self.state.lock().unwrap();
        for photo in photos.iter().rev() {
            state.edited.retain(|p| p != photo);
            state.edited.push(*photo);
        }
        if !photos.is_empty() {
            self.ready.notify_all();
        }
    }

    /// Whether any thumbnail is being made, or will be right after.
    pub fn is_busy(&self) -> bool {
        let state = self.state.lock().unwrap();
        !(state.busy.is_empty() && state.wanted.is_empty() && state.edited.is_empty())
    }

    /// Holds back photos nobody is looking at.
    pub fn pause(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
        self.ready.notify_all();
    }

    /// Looks for work again after photos or drives have changed.
    pub fn refresh(&self) {
        let mut state = self.state.lock().unwrap();
        state.finished = false;
        state.skip.clear();
        self.ready.notify_all();
    }

    pub fn wake(&self) {
        // Taking the lock means no thread is between checking and waiting.
        drop(self.state.lock().unwrap());
        self.ready.notify_all();
    }

    fn next(&self, shared: &Shared) -> Option<Job> {
        let mut state = self.state.lock().unwrap();
        loop {
            if shared.closing() {
                return None;
            }
            let todo = |state: &State, photo: &u32| {
                !state.busy.contains(photo)
                    && !state.skip.contains(photo)
                    && !shared.thumbs.has(*photo)
            };
            let free = state.edited.iter().rposition(|p| !state.busy.contains(p));
            if let Some(at) = free {
                let photo = state.edited.remove(at);
                state.busy.insert(photo);
                return Some(Job::Develop(photo));
            }
            while let Some(photo) = state.wanted.pop() {
                if todo(&state, &photo) {
                    state.busy.insert(photo);
                    return Some(Job::Photo(photo, true));
                }
            }
            while let Some(photo) = state.asked.pop() {
                if todo(&state, &photo) {
                    state.busy.insert(photo);
                    return Some(Job::Photo(photo, false));
                }
            }
            if !state.paused {
                while let Some(photo) = state.backlog.pop() {
                    if todo(&state, &photo) {
                        state.busy.insert(photo);
                        return Some(Job::Photo(photo, false));
                    }
                }
                if !state.finished && !state.refilling {
                    state.refilling = true;
                    // Cleared by `refresh` if something changes meanwhile.
                    state.finished = true;
                    return Some(Job::Refill(&state.busy | &state.skip));
                }
            }
            state = self.ready.wait(state).unwrap();
        }
    }
}

pub fn work(shared: &Shared) {
    let queue = &shared.sharpener;
    while let Some(job) = queue.next(shared) {
        match job {
            Job::Refill(except) => {
                priority::background();
                let online: HashSet<i64> = shared.online.read().unwrap().keys().copied().collect();
                let found = shared
                    .catalog
                    .lock()
                    .unwrap()
                    .without_thumb(REFILL, |photo, volume| {
                        online.contains(&volume) && !except.contains(&photo)
                    });
                let full = shared.room() < SPARE;
                let mut state = queue.state.lock().unwrap();
                state.refilling = false;
                match found {
                    Ok(photos) if full && !photos.is_empty() => {
                        drop(state);
                        shared.report(&anyhow::anyhow!(
                            "Your disk is almost full, so thumbnails are only made for photos you look at"
                        ));
                    }
                    Ok(mut photos) => {
                        photos.reverse();
                        if !photos.is_empty() {
                            state.finished = false;
                        }
                        state.backlog = photos;
                    }
                    Err(error) => {
                        drop(state);
                        shared.report(&error);
                    }
                }
                queue.ready.notify_all();
            }
            Job::Develop(photo) => {
                priority::loading();
                let develop = || edits::develop(shared, photo);
                match shared.stats.time(Measure::Develop, develop) {
                    Ok(true) => {}
                    // Once there's a thumbnail of the original, it's up again.
                    Ok(false) => drop(sharpen(shared, photo, true)),
                    // It stays marked, and is tried again next time.
                    Err(error) => {
                        shared.report(&error.context("An edited photo has no new thumbnail"));
                    }
                }
                queue.state.lock().unwrap().busy.remove(&photo);
                queue.ready.notify_all();
                (shared.changed)();
            }
            Job::Photo(photo, watched) => {
                if watched {
                    priority::loading();
                } else {
                    priority::background();
                }
                let done = sharpen(shared, photo, watched);
                shared.status.lock().unwrap().fetch = queue.asked();
                let mut state = queue.state.lock().unwrap();
                state.busy.remove(&photo);
                if done.is_err() {
                    state.skip.insert(photo);
                } else {
                    drop(state);
                    (shared.changed)();
                }
            }
        }
    }
}

fn sharpen(shared: &Shared, photo: u32, watched: bool) -> Result<()> {
    let files = shared.catalog.lock().unwrap().files(photo)?;
    let path = shared.on_drive(&files);
    let mut digests = None;
    let (tiles, thumb) = match &path {
        Some(path) => {
            digests = media::digests(path).ok();
            let sharpen = || media::sharpen(path);
            shared.stats.time(Measure::Sharpen, sharpen)?
        }
        None => {
            let (_, preview) = fetch(shared, &files, Size::Small, watched)?;
            let sharpen = || media::from_preview(&preview);
            shared.stats.time(Measure::Sharpen, sharpen)?
        }
    };

    let catalog = shared.catalog.lock().unwrap();
    // The file may have been replaced while we were reading it.
    ensure!(catalog.files(photo)? == files, "changed meanwhile");
    for (level, tile) in tiles.iter().enumerate() {
        shared.tiles.write(level, photo, tile)?;
    }
    let place = shared.thumbs.append(&thumb)?;
    catalog.set_thumb(photo, place)?;
    shared.thumbs.set(photo, Some(place));
    let reshaped = match media::shape(&thumb) {
        Some(shape) => shared.know_shape(&catalog, photo, shape)?,
        None => false,
    };
    drop(catalog);
    if reshaped {
        shared.rebuild_view();
    }
    shared.stacks.look_again();
    shared.glances.look_again();
    shared.sight.lookout.look_again();
    shared.faces.lookout.look_again();
    shared.versions.sharpened(photo);
    {
        let mut status = shared.status.lock().unwrap();
        status.unsharp = status.unsharp.saturating_sub(1);
    }
    if shared.edit(photo).is_some() {
        shared.sharpener.develop(&[photo]);
    }
    if path.is_none() {
        // Until now there was nothing to see.
        shared.picture_changed(photo);
    }
    if let Some(digests) = digests {
        shared.know_digests(photo, &digests)?;
    }
    Ok(())
}

/// The drive or cloud library a file is on, where it is there, and its stamp.
pub type File = (i64, String, Stamp);

/// Gets a picture of a photo that is only in the cloud, and tells of which file.
pub fn fetch<'a>(
    shared: &Shared,
    files: &'a [File],
    size: Size,
    watched: bool,
) -> Result<(&'a File, Vec<u8>)> {
    let (file, service) = {
        let online = shared.online.read().unwrap();
        let there = |file: &'a File| match online.get(&file.0) {
            Some(Reach::Cloud(service)) => Some((file, *service)),
            _ => None,
        };
        files.iter().find_map(there).context("not plugged in")?
    };
    let (log, service) = (&shared.stats.log, &shared.services[service]);
    let started = Instant::now();
    let result = log.while_loading(|| service.picture(&file.1, size, watched));
    let took = started.elapsed();
    // Quitting stops them all, which isn't their fault.
    if !shared.closing() {
        let (measure, what) = match size {
            Size::Small => (Measure::FetchSmall, "preview"),
            Size::Screen(_) => (Measure::FetchScreen, "window size"),
            Size::Full(_) => (Measure::FetchFull, "every pixel"),
        };
        let name = shared.name_of(file.0, &file.1);
        let (measure, line) = match &result {
            Ok(picture) => {
                let pixels = media::dimensions(picture);
                let pixels = pixels.map(|(w, h)| format!(", {w} × {h}"));
                let words = format!("{name}: {what}{}", pixels.unwrap_or_default());
                (measure, Line::new(Topic::Cloud, service.name(), words))
            }
            Err(error) => {
                let words = format!("{name}: no {what}. {error:#}");
                let line = Line::new(Topic::Problem, service.name(), words);
                (Measure::FetchFailed, line)
            }
        };
        let bytes = result.as_ref().map_or(0, |picture| picture.len());
        shared.stats.note_from(measure, service.id(), took, bytes);
        log.add(line.took(took).bytes(bytes as u64));
    }
    if let Err(error) = &result
        && let Some(trouble) = error.downcast_ref::<Trouble>()
        && !shared.closing()
    {
        // It's not about this photo: nothing works any more.
        cloud::unreachable(shared, file.0, trouble.to_string())?;
    }
    Ok((file, result?))
}

impl Shared {
    /// What to call a file in the log.
    pub fn name_of(&self, volume: i64, path: &str) -> String {
        let name = self.reader.lock().unwrap().file_name(volume, path);
        name.ok().flatten().unwrap_or_else(|| "A photo".into())
    }

    /// A copy that can be read right now, given a photo's files.
    pub fn on_drive(&self, files: &[File]) -> Option<PathBuf> {
        let online = self.online.read().unwrap();
        let paths = files.iter().filter_map(|(volume, path, _)| {
            let Reach::Mounted(mount) = online.get(volume)? else {
                return None;
            };
            Some(volumes::place(mount, path))
        });
        paths.into_iter().find(|path| path.exists())
    }

    /// Records checksums. If a photo in the cloud has the same, the two become
    /// one. Returns which one is left.
    pub fn know_digests(&self, mut photo: u32, digests: &[Digest]) -> Result<u32> {
        for digest in digests {
            photo = self.know_digest(photo, digest)?;
        }
        Ok(photo)
    }

    fn know_digest(&self, photo: u32, digest: &Digest) -> Result<u32> {
        let mut catalog = self.catalog.lock().unwrap();
        let joined = catalog.transaction(|c| c.set_digest(photo, digest))?;
        let Some((left, gone)) = joined else {
            return Ok(photo);
        };
        // The catalog has done the same.
        let edit = self.edits.write().unwrap().remove(&gone);
        if let Some(edit) = edit {
            self.edits.write().unwrap().entry(left).or_insert(edit);
            self.marks.set_edited(left, true);
            self.sharpener.develop(&[left]);
        }
        if self.marks.get(left).said() == Mark::default() {
            self.marks.set(left, self.marks.get(gone));
        }
        self.marks.set(gone, Mark::default());
        self.marks.set_edited(gone, false);
        self.versions.load(&catalog)?;
        self.drop_orphans(&mut catalog, &[gone])?;
        self.check_kept(&catalog, &[left, gone])?;
        drop(catalog);
        self.versions.look_again();
        self.rebuild_view();
        Ok(left)
    }
}
