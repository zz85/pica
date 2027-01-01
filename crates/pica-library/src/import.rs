//! The first import pass: finds photos in the added folders and keeps up with
//! changes to files and drives.
//!
//! Progress is saved per file, so quitting or pulling a drive loses nothing.
//! Files are only ever read here.

use crate::{
    catalog::{self, Catalog, Found, Recorded, Stamp},
    dates::{self, Origin},
    library::{Progress, Reach, Shared},
    log::{Line, Topic, count},
    media::{self, Reading},
    priority,
    stats::Measure,
    takeout,
    volumes::{self, Volume},
};
use anyhow::{Context, Result, ensure};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{HashMap, HashSet},
    fs::Metadata,
    os::macos::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, sync_channel},
    },
    thread,
    time::{Duration, Instant, UNIX_EPOCH},
};

pub enum Message {
    /// Look at a folder, or keep it right away.
    Open(PathBuf, bool),
    Keep(i64),
    Close(i64),
    /// Something changed at this path.
    Touched(PathBuf),
    /// Files are back in these folders.
    Restored(Vec<PathBuf>),
    Quit,
}

const DRIVE_CHECK: Duration = Duration::from_secs(2);
/// Copying a folder touches it many times, so wait for a quiet moment.
const SETTLE: Duration = Duration::from_secs(1);
/// Never fill the disk further than this.
const SPARE: u64 = 1 << 30;
/// Anything smaller is an icon or a stray thumbnail, not a photo.
const SMALLEST: u64 = 16 << 10;
const BATCH: usize = 512;
const BATCH_TIME: Duration = Duration::from_millis(200);

pub fn run(shared: &Shared, send: Sender<Message>, receive: Receiver<Message>) -> Result<()> {
    let library = shared.dir.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if event.kind.is_access() {
            return;
        }
        for path in event.paths {
            // Our own files change all the time.
            if !path.starts_with(&library) {
                let _ = send.send(Message::Touched(path));
            }
        }
    })?;
    let mut importer = Importer {
        shared,
        watcher,
        mounted: Vec::new(),
        due: HashMap::new(),
        checked: Instant::now(),
    };
    importer.check_drives(true)?;
    loop {
        if shared.closing() {
            return Ok(());
        }
        if importer.checked.elapsed() >= DRIVE_CHECK {
            importer.check_drives(false)?;
        }
        let now = Instant::now();
        let ready = importer.due.iter().find(|(_, at)| **at <= now);
        if let Some((&source, _)) = ready {
            importer.due.remove(&source);
            importer.scan(source)?;
            continue;
        }
        let next = importer.due.values().min().copied();
        let wait = next.map_or(DRIVE_CHECK, |at| at.saturating_duration_since(now));
        match receive.recv_timeout(wait.min(DRIVE_CHECK)) {
            Ok(Message::Open(path, keep)) => {
                importer.open(&path, keep)?;
                shared.took_up();
            }
            Ok(Message::Keep(source)) => {
                importer.keep(source)?;
                shared.took_up();
            }
            Ok(Message::Close(source)) => {
                importer.close(source)?;
                shared.took_up();
            }
            Ok(Message::Touched(path)) => importer.touched(&path, SETTLE)?,
            Ok(Message::Restored(folders)) => {
                for folder in folders {
                    importer.touched(&folder, Duration::ZERO)?;
                }
            }
            Ok(Message::Quit) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

struct Importer<'a> {
    shared: &'a Shared,
    watcher: RecommendedWatcher,
    mounted: Vec<Volume>,
    /// Sources to scan, and when.
    due: HashMap<i64, Instant>,
    checked: Instant,
}

impl Importer<'_> {
    /// Notices drives coming and going.
    fn check_drives(&mut self, first: bool) -> Result<()> {
        self.checked = Instant::now();
        let mounted = volumes::mounted();
        if mounted == self.mounted && !first {
            return Ok(());
        }
        self.mounted = mounted;
        let (known, sources) = {
            let catalog = self.shared.catalog.lock().unwrap();
            (catalog.volumes()?, catalog.sources()?)
        };
        let mut online: HashMap<i64, Reach> = self
            .mounted
            .iter()
            .filter_map(|v| Some((*known.get(&v.uuid)?, Reach::Mounted(v.mount.clone()))))
            .collect();
        let before = {
            let mut shared = self.shared.online.write().unwrap();
            // The cloud comes and goes on its own.
            let cloud = shared.iter();
            let cloud = cloud.filter(|(_, reach)| matches!(reach, Reach::Cloud(_)));
            online.extend(cloud.map(|(id, reach)| (*id, reach.clone())));
            std::mem::replace(&mut *shared, online.clone())
        };
        for source in &sources {
            let (was, is) = (before.get(&source.volume), online.get(&source.volume));
            if was == is {
                continue;
            }
            if let Some(Reach::Mounted(mount)) = was {
                let _ = self.watcher.unwatch(&mount.join(&source.path));
            }
            if let Some(Reach::Mounted(mount)) = is {
                self.watch(&mount.join(&source.path));
                self.due.insert(source.id, Instant::now());
            }
        }
        self.shared.sharpener.refresh();
        self.shared.update_sources()
    }

    fn watch(&mut self, path: &Path) {
        // Without this, changes are found at the next launch instead.
        if let Err(error) = self.watcher.watch(path, RecursiveMode::Recursive) {
            eprintln!("can't watch {}: {error}", path.display());
        }
    }

    fn open(&mut self, path: &Path, keep: bool) -> Result<()> {
        // It may be on a drive that has just been plugged in, or on the one that was there
        // before.
        self.check_drives(false)?;
        let located = path.canonicalize().ok().and_then(|path| {
            let (volume, inside) = volumes::locate(&self.mounted, &path)?;
            Some((path.clone(), volume.clone(), inside))
        });
        let Some((path, volume, inside)) = located.filter(|l| l.0.is_dir()) else {
            let error = anyhow::anyhow!("Can't open {}", path.display());
            self.shared.report(&error);
            return Ok(());
        };
        let source = {
            let catalog = self.shared.catalog.lock().unwrap();
            let id = catalog.volume(&volume.uuid, &volume.name)?;
            let source = catalog.add_source(id, &inside)?;
            let reach = Reach::Mounted(volume.mount);
            self.shared.online.write().unwrap().insert(id, reach);
            source
        };
        self.watch(&path);
        self.due.insert(source, Instant::now());
        if keep {
            return self.keep(source);
        }
        self.shared.switch_view(None, Some(source));
        self.shared.rebuild_view();
        self.shared.update_sources()
    }

    fn find(&self, source: i64) -> Result<Option<catalog::Source>> {
        let sources = self.shared.catalog.lock().unwrap().sources()?;
        Ok(sources.into_iter().find(|s| s.id == source))
    }

    fn keep(&mut self, id: i64) -> Result<()> {
        let Some(source) = self.find(id)? else {
            return Ok(());
        };
        let mut catalog = self.shared.catalog.lock().unwrap();
        let notes = takeout::setting(id);
        if catalog
            .setting(&notes)?
            .is_some_and(|hash| !hash.is_empty())
        {
            // What's in Google Photos is kept, too, and that's read again.
            catalog.set_setting(&notes, "")?;
            self.due.insert(id, Instant::now());
        }
        catalog.transaction(|c| c.keep_source(&source))?;
        let photos = catalog.photos_in(&source)?;
        self.shared.check_kept(&catalog, &photos)?;
        drop(catalog);
        self.shared.sharpener.refresh();
        self.shared.rebuild_view();
        self.shared.update_sources()
    }

    fn close(&mut self, id: i64) -> Result<()> {
        self.shared.closed.lock().unwrap().remove(&id);
        self.due.remove(&id);
        let Some(source) = self.find(id)? else {
            return Ok(());
        };
        let mut catalog = self.shared.catalog.lock().unwrap();
        let photos = catalog.transaction(|c| {
            c.set_setting(&takeout::setting(id), "")?;
            c.close_source(&source)
        })?;
        self.shared.drop_orphans(&mut catalog, &photos)?;
        drop(catalog);
        let mut online = self.shared.online.write().unwrap();
        let mut signed_in = false;
        match online.get(&source.volume) {
            Some(Reach::Mounted(mount)) => {
                let _ = self.watcher.unwatch(&mount.join(&source.path));
            }
            Some(Reach::Cloud(_)) => {
                signed_in = true;
                online.remove(&source.volume);
            }
            None => {}
        }
        drop(online);
        self.shared.troubles.lock().unwrap().remove(&source.volume);
        if source.service.is_some() {
            self.shared.closeups.forget_all(source.volume);
        }
        self.shared.switch_view(Some(Some(id)), None);
        self.shared.rebuild_view();
        self.shared.update_sources()?;
        self.sign_out(&source, signed_in)
    }

    /// Forgets the sign-in to a cloud library that was closed, unless it opens the
    /// library of someone else by now.
    fn sign_out(&self, closed: &catalog::Source, signed_in: bool) -> Result<()> {
        if closed.service.is_none() || closed.exported {
            return Ok(());
        }
        let sources = self.shared.catalog.lock().unwrap().sources()?;
        let mut others = sources.iter().filter(|s| s.door == closed.door);
        if !signed_in && others.any(|other| !other.exported) {
            return Ok(());
        }
        let mut services = self.shared.services.iter();
        let service = services.find(|s| Some(s.door()) == closed.door.as_deref());
        service.map_or(Ok(()), |service| service.sign_out())
    }

    /// Reads the sources a path is in again, after a while.
    fn touched(&mut self, path: &Path, wait: Duration) -> Result<()> {
        // A name without a known ending may be a folder that moved.
        if media::kind(path).is_none() && path.extension().is_some() && !path.is_dir() {
            return Ok(());
        }
        let Some((volume, inside)) = volumes::locate(&self.mounted, path) else {
            return Ok(());
        };
        let catalog = self.shared.catalog.lock().unwrap();
        let Some(&volume) = catalog.volumes()?.get(&volume.uuid) else {
            return Ok(());
        };
        for source in catalog.sources()? {
            if source.contains(volume, &inside) {
                self.due.insert(source.id, Instant::now() + wait);
            }
        }
        Ok(())
    }

    fn scan(&mut self, id: i64) -> Result<()> {
        let Some(source) = self.find(id)? else {
            return Ok(());
        };
        let reach = self
            .shared
            .online
            .read()
            .unwrap()
            .get(&source.volume)
            .cloned();
        let Some(Reach::Mounted(mount)) = reach else {
            return Ok(());
        };
        self.shared.sharpener.pause(true);
        let result = scan(self.shared, &source, &mount);
        self.shared.status.lock().unwrap().scan = None;
        self.shared.sharpener.pause(false);
        self.shared.sharpener.refresh();
        self.shared.versions.look_again();
        self.shared.rebuild_view();
        self.shared.update_sources()?;
        // A folder that can't be scanned is no reason to stop everything.
        if let Err(error) = result.with_context(|| format!("Reading {}", source.name())) {
            self.shared.report(&error);
        }
        Ok(())
    }
}

struct Walk {
    files: Vec<(String, Stamp)>,
    /// JSON files, which may be about them.
    notes: Vec<(String, Stamp)>,
    /// Folders that couldn't be listed. What was in them is unknown, not gone.
    unread: Vec<String>,
}

/// Lists the photos in a folder, in order of path.
fn walk(folder: &catalog::Source, mount: &Path, library: &Path) -> Walk {
    let mut walk = Walk {
        files: Vec::new(),
        notes: Vec::new(),
        unread: Vec::new(),
    };
    // Other drives have sources of their own.
    let mounts: Vec<PathBuf> = volumes::mounted().into_iter().map(|v| v.mount).collect();
    let mut folders = vec![folder.path.clone()];
    while let Some(folder) = folders.pop() {
        let path = mount.join(&folder);
        let Ok(entries) = std::fs::read_dir(&path) else {
            walk.unread.push(folder);
            continue;
        };
        let mut inside = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                walk.unread.push(folder.clone());
                break;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let below = if folder.is_empty() {
                name.to_owned()
            } else {
                format!("{folder}/{name}")
            };
            // Also skips the "._" files macOS leaves on other drives.
            if name.starts_with('.') {
                continue;
            }
            let Ok(info) = entry.metadata() else {
                walk.unread.push(below);
                continue;
            };
            if info.is_dir() {
                let own = entry.path() == library;
                let mounted = mounts.iter().any(|m| *m == entry.path());
                if worth_entering(&entry.path(), &info) && !own && !mounted {
                    inside.push(below);
                }
            } else if info.is_file()
                && info.len() >= SMALLEST
                && media::kind(Path::new(name)).is_some()
            {
                walk.files.push((below, Stamp::of(&info)));
            } else if name.ends_with(".json") && info.len() <= takeout::LARGEST {
                walk.notes.push((below, Stamp::of(&info)));
            }
        }
        inside.sort_unstable_by(|a, b| b.cmp(a));
        folders.append(&mut inside);
    }
    walk.files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    walk.notes.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    walk
}

/// Leaves out what isn't the user's own when looking through a whole drive.
fn worth_entering(path: &Path, info: &Metadata) -> bool {
    const HIDDEN: u32 = 0x8000;
    // These look like files in Finder, and belong to other apps.
    const PACKAGES: [&str; 6] = [
        "photoslibrary",
        "photolibrary",
        "aplibrary",
        "lrdata",
        "app",
        "bundle",
    ];
    const SYSTEM: [&str; 3] = ["/System", "/Library", "/Applications"];
    let extension = path.extension().unwrap_or_default();
    let package = PACKAGES.iter().any(|p| extension.eq_ignore_ascii_case(p));
    // Pictures in code are icons and test images.
    let code = path.ends_with("node_modules") || path.join(".git").exists();
    let system = SYSTEM.iter().any(|s| path == Path::new(s));
    info.st_flags() & HIDDEN == 0 && !package && !code && !system
}

struct Outcome {
    path: String,
    stamp: Stamp,
    result: Result<Content>,
}

/// What's in a file.
enum Content {
    /// A photo or a video. Its picture is left out if we already have it.
    Photo(Box<Found>, Option<Box<Reading>>),
    /// The moving part of the Live Photo with this path.
    Companion(String),
}

/// The photos that a video may be the moving part of: those with the same name. `photos`
/// has them by their path, without its end.
fn stills_of<'a>(video: &str, photos: &'a HashMap<&str, Vec<&str>>) -> &'a [&'a str] {
    let is_video = media::is_video(Path::new(video));
    let stills = is_video.then(|| photos.get(stem(video))).flatten();
    stills.map_or(&[], Vec::as_slice)
}

fn stem(path: &str) -> &str {
    path.rsplit_once('.').map_or(path, |(stem, _)| stem)
}

fn scan(shared: &Shared, folder: &catalog::Source, mount: &Path) -> Result<()> {
    let started = Instant::now();
    let (known, companions) = {
        let catalog = shared.catalog.lock().unwrap();
        (catalog.known(folder)?, catalog.companions(folder)?)
    };
    let walk = walk(folder, mount, &shared.dir);
    let seen: HashSet<&str> = walk.files.iter().map(|f| f.0.as_str()).collect();
    let gone: Vec<&String> = known
        .keys()
        .filter(|path| !seen.contains(path.as_str()))
        .filter(|path| !walk.unread.iter().any(|u| Path::new(path).starts_with(u)))
        .collect();
    let photos = walk.files.iter().map(|file| file.0.as_str());
    let photos = photos.filter(|path| !media::is_video(Path::new(path)));
    let photos = photos.fold(HashMap::<&str, Vec<&str>>::new(), |mut all, path| {
        all.entry(stem(path)).or_default().push(path);
        all
    });
    let stamps: HashMap<&str, Stamp> = walk.files.iter().map(|(p, s)| (p.as_str(), *s)).collect();
    let is_fresh = |path: &str, stamp: Stamp| {
        // Whether a video belongs to a photo also depends on that.
        let changed = |path: &str| known.get(path) != stamps.get(path);
        let stills = stills_of(path, &photos);
        known.get(path) != Some(&stamp)
            || stills.iter().any(|still| changed(still))
            || companions
                .get(path)
                .is_some_and(|of| !stills.contains(&&**of))
    };
    let fresh: Vec<&(String, Stamp)> = walk
        .files
        .iter()
        .filter(|(path, stamp)| is_fresh(path, *stamp))
        .collect();

    let mut progress = Progress {
        name: folder.name().to_owned(),
        done: 0,
        total: fresh.len() as u32,
        failed: 0,
    };
    let cancelled = || shared.closing() || shared.closed.lock().unwrap().contains(&folder.id);
    let pulled = AtomicBool::new(false);
    let still_there = || volumes::mounted().iter().any(|v| v.mount == mount);
    if !fresh.is_empty() {
        shared.status.lock().unwrap().scan = Some(progress.clone());
        (shared.changed)();
        let next = AtomicUsize::new(0);
        let (send, receive) = sync_channel::<Outcome>(BATCH);
        thread::scope(|scope| -> Result<()> {
            let threads = thread::available_parallelism().map_or(4, |n| n.get());
            for _ in 0..threads {
                let send = send.clone();
                let (fresh, next, pulled) = (&fresh, &next, &pulled);
                let photos = &photos;
                let database = shared.dir.join("catalog.db");
                scope.spawn(move || -> Result<()> {
                    priority::loading();
                    let catalog = Catalog::open(&database)?;
                    // Taken one by one, so that photos stored near each other in
                    // a folder also end up near each other in the tile file.
                    while let Some((path, stamp)) = fresh.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        if cancelled() || pulled.load(Ordering::Relaxed) {
                            break;
                        }
                        let outcome = Outcome {
                            path: path.clone(),
                            stamp: *stamp,
                            result: shared.stats.time(Measure::Read, || {
                                let stills = stills_of(path, photos);
                                read(&catalog, mount, path, *stamp, stills)
                            }),
                        };
                        if send.send(outcome).is_err() {
                            break;
                        }
                    }
                    Ok(())
                });
            }
            drop(send);
            let mut open = true;
            while open {
                let started = Instant::now();
                let mut batch = Vec::new();
                while batch.len() < BATCH {
                    let left = BATCH_TIME.saturating_sub(started.elapsed());
                    match receive.recv_timeout(left) {
                        Ok(outcome) => batch.push(outcome),
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => {
                            open = false;
                            break;
                        }
                    }
                }
                if batch.is_empty() {
                    continue;
                }
                let failed = batch.iter().any(|o| o.result.is_err());
                if failed && !still_there() {
                    // Not the files' fault.
                    pulled.store(true, Ordering::Relaxed);
                    batch.retain(|o| o.result.is_ok());
                }
                progress.done += batch.len() as u32;
                store(shared, folder, mount, batch)?;
                shared.status.lock().unwrap().scan = Some(progress.clone());
                shared.rebuild_view();
            }
            Ok(())
        })?;
    }

    let (name, all) = (folder.name(), walk.files.len());
    let words = format!(
        "“{name}”: {}, {} of them new",
        count(all, "photo"),
        fresh.len()
    );
    let line = Line::new(Topic::App, "Import", words);
    shared.stats.log.add(line.took(started.elapsed()));

    // Only now, so a file that moved is already known in its new place.
    let forget = !gone.is_empty();
    if cancelled() || pulled.load(Ordering::Relaxed) || (forget && !still_there()) {
        return Ok(());
    }
    takeout::read(shared, folder, mount, &walk.files, &walk.notes)?;
    if !forget {
        return Ok(());
    }
    let mut catalog = shared.catalog.lock().unwrap();
    let photos = catalog.transaction(|catalog| {
        let mut photos = Vec::new();
        for path in gone {
            photos.extend(catalog.forget(folder.volume, path)?);
        }
        Ok(photos)
    })?;
    shared.check_kept(&catalog, &photos)
}

/// Reads one file. `stills` are photos that it may be the moving part of.
fn read(
    catalog: &Catalog,
    mount: &Path,
    path: &str,
    stamp: Stamp,
    stills: &[&str],
) -> Result<Content> {
    let full = mount.join(path);
    let mut stills = stills.iter();
    if let Some(still) = stills.find(|still| media::are_pair(&mount.join(still), &full)) {
        return Ok(Content::Companion((*still).to_owned()));
    }
    let content = media::identity(&full)?;
    let reading = match catalog.find(&content)? {
        Some(_) => None,
        None => Some(media::read(&full)?),
    };
    // If it's also in the cloud, both become one photo.
    let digests = if reading.is_some() && catalog.may_be_in_cloud(stamp.size)? {
        media::digests(&full)?.to_vec()
    } else {
        Vec::new()
    };
    let details = match &reading {
        Some(reading) => reading.details.clone(),
        None => Default::default(),
    };
    let (taken, dated) = date(&full, &details)?;
    let found = Found {
        path: path.to_owned(),
        stamp,
        content,
        digests,
        taken,
        dated,
        details,
    };
    Ok(Content::Photo(Box::new(found), reading.map(Box::new)))
}

fn date(path: &Path, details: &media::Details) -> Result<(i64, Origin)> {
    if let Some(taken) = details.taken {
        return Ok((taken, Origin::Camera));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if let Some(taken) = dates::from_name(&name) {
        return Ok((taken, Origin::FileName));
    }
    let info = path.metadata()?;
    let times = [info.modified(), info.created()];
    let oldest = times.into_iter().flatten().min().unwrap_or(UNIX_EPOCH);
    Ok((dates::from_file_time(oldest), Origin::FileTime))
}

/// Saves a batch of photos and adds them to the timeline.
fn store(
    shared: &Shared,
    source: &catalog::Source,
    mount: &Path,
    batch: Vec<Outcome>,
) -> Result<()> {
    let volume = source.volume;
    ensure!(
        shared.room() > SPARE,
        "Your disk is full. Free some space, then start Pica again"
    );
    let mut catalog = shared.catalog.lock().unwrap();
    let mut added = Vec::new();
    let mut left = Vec::new();
    let mut digests = Vec::new();
    let mut problems = 0;
    catalog.transaction(|catalog| {
        for Outcome {
            path,
            stamp,
            result,
        } in batch
        {
            let (mut found, mut reading) = match result {
                Ok(Content::Photo(found, reading)) => (*found, reading.map(|reading| *reading)),
                Ok(Content::Companion(of)) => {
                    left.extend(catalog.record_companion(volume, &path, stamp, &of)?);
                    continue;
                }
                Err(error) => {
                    let missing = !mount.join(&path).exists();
                    if !missing {
                        let why = format!("{error:#}");
                        catalog.record_problem(volume, &path, stamp, &why)?;
                        let line = Line::new(Topic::Problem, "Import", format!("{path}: {why}"));
                        shared.stats.log.add(line);
                        left.extend(catalog.forget_photo(volume, &path)?);
                        problems += 1;
                    }
                    continue;
                }
            };
            if reading.is_none() && catalog.find(&found.content)?.is_none() {
                // The copy we were going to rely on has just changed.
                let Ok(again) = media::read(&mount.join(&path)) else {
                    continue;
                };
                found.details = again.details.clone();
                (found.taken, found.dated) = date(&mount.join(&path), &found.details)?;
                reading = Some(again);
            }
            let catalog::Outcome {
                recorded,
                left: before,
            } = catalog.record(volume, &found)?;
            left.extend(before);
            let mut place = None;
            if let (Recorded::New(photo), Some(reading)) = (recorded, &reading) {
                for (level, tile) in reading.tiles.iter().enumerate() {
                    shared.tiles.write(level, photo, tile)?;
                }
                // Just looking shouldn't use much space, so then thumbnails are
                // made for what's on screen.
                if let Some(thumb) = reading.thumb.as_ref().filter(|_| source.kept) {
                    let written = shared.thumbs.append(thumb)?;
                    catalog.set_thumb(photo, written)?;
                    place = Some(written);
                }
            }
            let facts = catalog.facts_of(photo_of(recorded))?.unwrap_or_default();
            added.push((recorded, facts, place));
            if !found.digests.is_empty() {
                digests.push((photo_of(recorded), found.digests));
            }
        }
        Ok(())
    })?;
    let mut new = Vec::new();
    for &(recorded, _, place) in &added {
        if let Recorded::New(photo) = recorded {
            shared.thumbs.set(photo, place);
            shared.picture_changed(photo);
            new.push(photo);
        }
    }
    let facts = added.into_iter();
    shared.know(facts.map(|(r, facts, _)| (photo_of(r), facts)).collect());
    // One of them may have been changed in place.
    shared.stacks.forget(&new);
    shared.glances.forget(&new);
    shared.sight.forget(&new)?;
    shared.faces.forget(&catalog, &new)?;
    if problems > 0 {
        shared.status.lock().unwrap().problems = catalog.problems()?.len() as u32;
    }
    shared.check_kept(&catalog, &left)?;
    drop(catalog);
    // It may be in several cloud libraries that each use another checksum.
    for (photo, digests) in digests {
        shared.know_digests(photo, &digests)?;
    }
    Ok(())
}

fn photo_of(recorded: Recorded) -> u32 {
    let (Recorded::New(photo) | Recorded::Copy(photo)) = recorded;
    photo
}
