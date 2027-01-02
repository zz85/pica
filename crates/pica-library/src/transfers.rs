//! Takes originals from one place to another: down from cloud libraries, up to
//! them, and from one to the other.

use crate::{
    changes::{Did, Done, Reached, apply, lost, reach},
    cloud::unreachable,
    import,
    library::{Progress, Reach, Shared},
    log::{Line, Topic},
    media, priority,
    stats::Measure,
    system::{keep_out_of_backups, room},
};
use anyhow::{Context, Result, ensure};
use pica_cloud::{Change, Item, Saved, Trouble, Upload, motion};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender},
    },
    time::Instant,
};
use tempfile::TempDir;

pub enum Order {
    /// Saves originals in a folder.
    Download { photos: Vec<u32>, to: PathBuf },
    /// Adds originals to a cloud library.
    Upload { photos: Vec<u32>, source: i64 },
}

/// Originals downloaded at once.
const DOWNLOADS: usize = 4;
const UPLOADS: usize = 3;
/// Never fill a drive further than this.
const SPARE: u64 = 1 << 30;
/// Where the folder of the last download is remembered.
const SETTING: &str = "downloads";

/// Carries out one order after another.
pub fn deliver(shared: &Shared, import: &Sender<import::Message>, orders: Receiver<Order>) {
    priority::background();
    if let Ok(Some(folder)) = shared.catalog.lock().unwrap().setting(SETTING) {
        shared.status.lock().unwrap().downloads = Some(folder.into());
    }
    for order in orders {
        if shared.closing() {
            return;
        }
        let result = match order {
            Order::Download { photos, to } => download(shared, import, &photos, &to),
            Order::Upload { photos, source } => upload(shared, &photos, source),
        };
        {
            let mut status = shared.status.lock().unwrap();
            (status.download, status.upload) = (None, None);
        }
        (shared.changed)();
        if let Err(error) = result {
            shared.report(&error);
        }
    }
}

fn download(
    shared: &Shared,
    import: &Sender<import::Message>,
    photos: &[u32],
    to: &Path,
) -> Result<()> {
    let online: HashMap<i64, Reach> = shared.online.read().unwrap().clone();
    let mut wanted: Vec<(i64, usize, String)> = Vec::new();
    let (mut bytes, mut out_of_reach) = (0, 0);
    {
        let catalog = shared.catalog.lock().unwrap();
        for &photo in photos {
            if shared.on_drive(&catalog.files(photo)?).is_some() {
                continue;
            }
            let nodes = catalog.nodes(photo)?.into_iter();
            let found = nodes
                .filter_map(|(volume, node, size)| match online.get(&volume)? {
                    Reach::Cloud(service) => Some((size, (volume, *service, node))),
                    Reach::Mounted(_) => None,
                })
                .next();
            match found {
                Some((size, node)) => {
                    bytes += size as u64;
                    wanted.push(node);
                }
                None => out_of_reach += 1,
            }
        }
    }
    ensure!(
        !wanted.is_empty() || out_of_reach == 0,
        "These photos can't be reached right now"
    );
    ensure!(!wanted.is_empty(), "You already have these photos");
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let free = room(to);
    ensure!(
        free >= bytes + SPARE,
        "These {} photos need {:.1} GB, and {} has {:.1} GB free",
        wanted.len(),
        bytes as f64 / 1e9,
        to.display(),
        free as f64 / 1e9
    );
    let folder = to.to_str().context("bad path")?;
    let catalog = shared.catalog.lock().unwrap();
    catalog.set_setting(SETTING, folder)?;
    drop(catalog);
    shared.status.lock().unwrap().downloads = Some(to.to_owned());
    shared.ask();
    let _ = import.send(import::Message::Open(to.to_owned(), true));

    let total = wanted.len() as u32;
    let (next, done, failed) = (AtomicUsize::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let without_clip = AtomicU32::new(0);
    let stopped = Mutex::new(None);
    let tell = || {
        let progress = Progress {
            name: match &wanted[..] {
                [first, rest @ ..] if rest.iter().all(|w| w.1 == first.1) => {
                    shared.services[first.1].name().into()
                }
                _ => "the cloud".into(),
            },
            done: done.load(Ordering::Relaxed),
            total,
            failed: failed.load(Ordering::Relaxed),
        };
        shared.status.lock().unwrap().download = Some(progress);
        (shared.changed)();
    };
    tell();
    std::thread::scope(|scope| {
        for _ in 0..DOWNLOADS.min(wanted.len()) {
            scope.spawn(|| {
                while let Some((volume, service, node)) =
                    wanted.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let gone = |volume| !shared.online.read().unwrap().contains_key(volume);
                    if shared.closing() || gone(volume) || stopped.lock().unwrap().is_some() {
                        return;
                    }
                    let result = bring(
                        shared,
                        (*volume, *service, node),
                        Wanted::All,
                        to,
                        &Journey::default(),
                    );
                    match result {
                        Ok(saved) => {
                            without_clip.fetch_add(!saved.whole as u32, Ordering::Relaxed);
                        }
                        Err(error) if error.is::<Trouble>() => {
                            *stopped.lock().unwrap() = Some((*volume, error));
                            return;
                        }
                        Err(_) => _ = failed.fetch_add(1, Ordering::Relaxed),
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                    tell();
                    let _ = import.send(import::Message::Touched(to.to_owned()));
                }
            });
        }
    });
    let (done, failed) = (done.into_inner(), failed.into_inner());
    if let Some((volume, error)) = stopped.into_inner().unwrap() {
        unreachable(shared, volume, format!("{error:#}"))?;
        return Err(error.context(format!("Stopped after {done} of {total} downloads")));
    }
    ensure!(
        failed == 0,
        "{failed} of {total} photos couldn't be downloaded"
    );
    ensure!(
        out_of_reach == 0,
        "{out_of_reach} photos can't be reached right now"
    );
    let without_clip = without_clip.into_inner();
    ensure!(
        without_clip == 0,
        "{without_clip} of these Live Photos came without the moving part"
    );
    Ok(())
}

/// What becomes of the photos in one upload.
#[derive(Default)]
struct Tally {
    sent: Vec<u32>,
    there: u32,
    without_clip: u32,
    failed: u32,
    error: Option<String>,
    /// Nothing works any more.
    stopped: bool,
}

/// Adds originals to a cloud library. Those that are only in another one come
/// from there.
fn upload(shared: &Shared, photos: &[u32], source: i64) -> Result<()> {
    let to = reach(shared, source)?;
    let next = AtomicUsize::new(0);
    let tally = Mutex::new(Tally::default());
    let tell = |tally: &Tally| {
        let progress = Progress {
            name: to.source.title(),
            done: tally.sent.len() as u32 + tally.there + tally.failed,
            total: photos.len() as u32,
            failed: tally.failed,
        };
        shared.status.lock().unwrap().upload = Some(progress);
        (shared.changed)();
    };
    tell(&Tally::default());
    std::thread::scope(|scope| {
        for _ in 0..UPLOADS.min(photos.len()) {
            scope.spawn(|| {
                while let Some(&photo) = photos.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if shared.closing() || tally.lock().unwrap().stopped {
                        return;
                    }
                    let sent = send(shared, &to, photo);
                    let mut tally = tally.lock().unwrap();
                    match sent {
                        Ok(Sent::New { photo, whole }) => {
                            tally.sent.push(photo);
                            tally.without_clip += !whole as u32;
                        }
                        Ok(Sent::WasThere) => tally.there += 1,
                        Err(error) => {
                            tally.failed += 1;
                            tally.stopped |= error.is::<Trouble>();
                            lost(shared, to.source.volume, &error);
                            tally.error.get_or_insert_with(|| format!("{error:#}"));
                        }
                    }
                    tell(&tally);
                }
            });
        }
    });
    let mut tally = tally.into_inner().unwrap();
    tally.sent.sort_unstable();
    shared.done.lock().unwrap().push(Done {
        source,
        name: to.source.title(),
        again: false,
        failed: photos.len() as u32 - tally.there - tally.sent.len() as u32,
        did: Did::Upload {
            there: tally.there,
            without_clip: tally.without_clip,
        },
        photos: tally.sent,
        error: tally.error,
    });
    shared.rebuild_view();
    shared.update_sources()
}

enum Sent {
    /// `whole` unless it left a clip behind. The photo may have turned out to be
    /// another one that we know.
    New {
        photo: u32,
        whole: bool,
    },
    WasThere,
}

fn send(shared: &Shared, to: &Reached, photo: u32) -> Result<Sent> {
    let volume = to.source.volume;
    // Taking it out of the trash is all it needs if it's in there.
    let there = |photo: u32| -> Result<Option<Sent>> {
        let nodes = shared.catalog.lock().unwrap().nodes(photo)?;
        match nodes.into_iter().find(|node| node.0 == volume) {
            Some((_, node, _)) => out_of_trash(shared, to, photo, node).map(Some),
            None => Ok(None),
        }
    };
    if let Some(sent) = there(photo)? {
        return Ok(sent);
    }
    let Original {
        file,
        on_the_way: _until_sent,
    } = original(shared, photo)?;
    // This may tell that it's there already.
    let photo = shared.know_digests(photo, &media::digests(&file)?)?;
    if let Some(sent) = there(photo)? {
        return Ok(sent);
    }
    let about = shared.catalog.lock().unwrap().describe(photo, |_| 0)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let upload = Upload {
        name: name.into_owned(),
        taken: Some(about.taken),
        clip: media::clip_of(&file),
        file,
    };
    let started = Instant::now();
    let result = to.service.upload(&upload);
    let took = started.elapsed();
    let (stats, name, who) = (&shared.stats, &upload.name, to.service.name());
    let line = match &result {
        Ok(sent) if sent.was_there => {
            Line::new(Topic::Cloud, who, format!("{name}: was there already"))
        }
        Ok(_) => {
            let bytes = upload.file.metadata().map_or(0, |file| file.len());
            stats.note_from(Measure::Upload, to.service.id(), took, bytes as usize);
            Line::new(Topic::Cloud, who, format!("{name}: uploaded")).bytes(bytes)
        }
        Err(error) => Line::new(
            Topic::Problem,
            who,
            format!("{name}: not uploaded. {error:#}"),
        ),
    };
    if !shared.closing() {
        stats.log.add(line.took(took));
    }
    let sent = result?;
    let mut catalog = shared.catalog.lock().unwrap();
    if catalog.at_node(volume, &sent.id)?.is_some() {
        drop(catalog);
        return out_of_trash(shared, to, photo, sent.id);
    }
    // Until the next list says more.
    let item = Item {
        id: sent.id,
        name: upload.name,
        size: upload.file.metadata()?.len(),
        taken: upload.taken,
        uploaded: Some(jiff::Timestamp::now().as_millisecond()),
        width: about.details.width,
        height: about.details.height,
        ..Item::default()
    };
    catalog.transaction(|catalog| catalog.record_copy(photo, volume, &item))?;
    shared.changes.fetch_add(1, Ordering::Relaxed);
    shared.check_kept(&catalog, &[photo])?;
    match sent.was_there {
        true => Ok(Sent::WasThere),
        false => Ok(Sent::New {
            photo,
            whole: upload.clip.is_none() || sent.with_clip,
        }),
    }
}

/// Makes sure that a photo the service has isn't in its trash.
fn out_of_trash(shared: &Shared, to: &Reached, photo: u32, node: String) -> Result<Sent> {
    let volume = to.source.volume;
    if !shared.catalog.lock().unwrap().is_trashed(volume, &node)? {
        return Ok(Sent::WasThere);
    }
    let change = Change::Trashed(false);
    let outcome = to.service.change(&change, &[node]);
    if let Some(error) = outcome.error {
        return Err(error.context("It's in the trash there"));
    }
    apply(shared, volume, &change, &outcome.done)?;
    Ok(Sent::New { photo, whole: true })
}

/// How far something is that comes from the cloud, and whether anyone still wants it.
#[derive(Debug, Default)]
pub struct Journey {
    there: AtomicU64,
    whole: AtomicU64,
    is_over: AtomicBool,
}

impl Journey {
    /// Bytes that are there, and how many it will be. None before it has begun.
    pub fn progress(&self) -> Option<(u64, u64)> {
        let whole = self.whole.load(Ordering::Relaxed);
        (whole > 0).then(|| (self.there.load(Ordering::Relaxed).min(whole), whole))
    }

    /// Nobody waits for it any more.
    pub fn end(&self) {
        self.is_over.store(true, Ordering::Relaxed);
    }

    fn is_over(&self) -> bool {
        self.is_over.load(Ordering::Relaxed)
    }
}

/// Saves an original in a folder, or what's wanted of it.
fn bring(
    shared: &Shared,
    (volume, service, node): (i64, usize, &str),
    wanted: Wanted,
    to: &Path,
    journey: &Journey,
) -> Result<Saved> {
    let (stats, service) = (&shared.stats, &shared.services[service]);
    let started = Instant::now();
    let on_its_way = |there| {
        journey.there.store(there, Ordering::Relaxed);
        !journey.is_over() && !shared.closing()
    };
    let result = stats.log.while_loading(|| match wanted {
        Wanted::All => service.download(node, to, &on_its_way),
        Wanted::Clip => service
            .clip(node, to, &on_its_way)
            .map(|file| Saved { file, whole: true }),
    });
    let what = match wanted {
        Wanted::All => "original file",
        Wanted::Clip => "moving part",
    };
    let took = started.elapsed();
    let (name, who) = (shared.name_of(volume, node), service.name());
    let line = match &result {
        Ok(saved) => {
            let bytes = saved.file.metadata().map_or(0, |file| file.len());
            stats.note_from(Measure::Download, service.id(), took, bytes as usize);
            Line::new(Topic::Cloud, who, format!("{name}: {what}")).bytes(bytes)
        }
        Err(error) => Line::new(Topic::Problem, who, format!("{name}: no {what}. {error:#}")),
    };
    if !shared.closing() && !journey.is_over() {
        stats.log.add(line.took(took));
    }
    result
}

/// An original that can be read.
#[derive(Clone)]
pub struct Original {
    pub file: PathBuf,
    /// Where it is if it came from the cloud. Goes away with the last one that has this.
    pub on_the_way: Option<Arc<TempDir>>,
}

impl Original {
    /// One that stays where it is.
    fn here(file: PathBuf) -> Self {
        Self {
            file,
            on_the_way: None,
        }
    }
}

/// Where originals are that come from the cloud and don't stay.
pub const ON_THE_WAY: &str = "on the way";

/// Finds an original on a drive, or else gets it from a cloud library.
pub fn original(shared: &Shared, photo: u32) -> Result<Original> {
    let (files, nodes) = {
        let catalog = shared.catalog.lock().unwrap();
        (catalog.files(photo)?, catalog.nodes(photo)?)
    };
    match shared.on_drive(&files) {
        Some(file) => Ok(Original::here(file)),
        None => Ok(fetch(shared, &nodes, Wanted::All, &Journey::default())?.0),
    }
}

/// What somebody wants to watch: a video, or the moving part of a Live Photo. What was
/// watched before may still be there.
pub fn moving(shared: &Shared, photo: u32, journey: &Journey) -> Result<Original> {
    let (files, nodes, spots) = {
        // Somebody is waiting, so not for the catalog.
        let reader = shared.reader.lock().unwrap();
        (
            reader.files(photo)?,
            reader.nodes(photo)?,
            reader.spots(photo)?,
        )
    };
    let is_video = shared.columns.read().unwrap().videos.contains_key(&photo);
    if let Some(file) = shared.on_drive(&files) {
        let found = match is_video {
            true => Some(Original::here(file)),
            false => part(shared, &file)?,
        };
        if let Some(found) = found {
            return Ok(found);
        }
    }
    if let Some(kept) = shared.closeups.video(&files) {
        return Ok(kept);
    }
    let (original, (volume, node)) = if is_video {
        fetch(shared, &nodes, Wanted::All, journey)?
    } else {
        let moves = |(volume, node, _): &&(i64, String, i64)| {
            let service = service_of(shared, *volume);
            service.is_some_and(|service| shared.services[service].moves(node))
        };
        let node = nodes
            .iter()
            .find(moves)
            .context("this photo doesn't move")?;
        let (got, from) = fetch(shared, std::slice::from_ref(node), Wanted::Clip, journey)?;
        match media::is_video(&got.file) {
            true => (got, from),
            false => {
                let part = part(shared, &got.file)?;
                (part.context("its moving part didn't come along")?, from)
            }
        }
    };
    let file = files
        .into_iter()
        .find(|file| (file.0, &file.1) == (volume, node));
    // What's private isn't left lying around.
    let private = spots.iter().any(|spot| spot.hidden || spot.trashed);
    if let Some(file) = file.filter(|_| !private) {
        shared.closeups.keep_video(file, &original);
    }
    Ok(original)
}

/// A video for another app. The system looks at the name of a file to find one, and in the
/// cloud that can be any name, also one of a program that would be started.
pub fn lend(shared: &Shared, photo: u32, journey: &Journey) -> Result<Original> {
    let original = moving(shared, photo, journey)?;
    ensure!(
        media::is_called_video(&original.file),
        "This file isn't called like a video, so it wasn't opened"
    );
    Ok(original)
}

/// Whether a photo on a disk or in the cloud is a Live Photo whose moving part can be had.
pub fn moves(shared: &Shared, photo: u32) -> Result<bool> {
    let (files, nodes) = {
        let reader = shared.reader.lock().unwrap();
        (reader.files(photo)?, reader.nodes(photo)?)
    };
    if shared.columns.read().unwrap().videos.contains_key(&photo) {
        return Ok(false);
    }
    if let Some(file) = shared.on_drive(&files)
        && (media::clip_of(&file).is_some() || motion::inside(&file)?.is_some())
    {
        return Ok(true);
    }
    Ok(nodes.iter().any(|(volume, node, _)| {
        let service = service_of(shared, *volume);
        service.is_some_and(|service| shared.services[service].moves(node))
    }))
}

/// The moving part of a photo that's on a disk, which can be in the same file.
fn part(shared: &Shared, photo: &Path) -> Result<Option<Original>> {
    if let Some(file) = media::clip_of(photo) {
        return Ok(Some(Original::here(file)));
    }
    let Some(place) = motion::inside(photo)? else {
        return Ok(None);
    };
    let folder = aside(shared)?;
    let file = folder.path().join("clip.mp4");
    let mut from = File::open(photo)?;
    from.seek(SeekFrom::Start(place.start))?;
    let mut from = from.take(place.end - place.start);
    std::io::copy(&mut from, &mut File::create(&file)?)?;
    Ok(Some(Original {
        file,
        on_the_way: Some(Arc::new(folder)),
    }))
}

/// A folder for what doesn't stay.
fn aside(shared: &Shared) -> Result<TempDir> {
    let all = shared.dir.join(ON_THE_WAY);
    std::fs::create_dir_all(&all)?;
    keep_out_of_backups(&all);
    Ok(tempfile::tempdir_in(all)?)
}

/// The cloud library that a volume stands for, if it can be reached now.
fn service_of(shared: &Shared, volume: i64) -> Option<usize> {
    match shared.online.read().unwrap().get(&volume)? {
        Reach::Cloud(service) => Some(*service),
        _ => None,
    }
}

/// What to get of a photo.
#[derive(Clone, Copy, PartialEq)]
enum Wanted {
    All,
    /// Only what moves of a Live Photo.
    Clip,
}

/// Gets an original from a cloud library. Tells which of these it was.
fn fetch<'a>(
    shared: &Shared,
    nodes: &'a [(i64, String, i64)],
    wanted: Wanted,
    journey: &Journey,
) -> Result<(Original, (i64, &'a String))> {
    ensure!(
        !nodes.is_empty(),
        "the original isn't on a drive that's plugged in"
    );
    let found = nodes.iter().find_map(|(volume, node, size)| {
        Some((*volume, service_of(shared, *volume)?, node, *size))
    });
    let (volume, service, node, size) = found.context("the original can't be reached right now")?;
    ensure!(
        shared.room() >= size as u64 + SPARE,
        "there's no room for the original on the way"
    );
    if wanted == Wanted::All {
        // Nobody says how large the others are.
        journey.whole.store(size as u64, Ordering::Relaxed);
    }
    let folder = aside(shared)?;
    let from = (volume, service, &**node);
    let result = bring(shared, from, wanted, folder.path(), journey);
    let saved = result.inspect_err(|error| lost(shared, volume, error))?;
    let original = Original {
        file: saved.file,
        on_the_way: Some(Arc::new(folder)),
    };
    Ok((original, (volume, node)))
}
