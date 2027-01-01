//! Makes photos larger when the user asks for it, and keeps what comes out of that.
//!
//! Originals stay as they are. A larger version is a file next to the catalog, and takes
//! the place of the original wherever its pixels are needed: on the screen, in exported
//! files and in collages. What's known about the photo still comes from the original.

use crate::{
    catalog::Catalog,
    library::Shared,
    log::{Line, Topic},
    media,
    models::Readiness,
    priority,
    sharpen::SPARE,
    transfers,
};
use anyhow::{Result, ensure};
use pica_models::{Enlarger, Upscaler, files::Model};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// How files begin that aren't complete.
const UNFINISHED: &str = "unfinished";
/// Exported files are made from these, so they have to be a bit better.
const QUALITY: f64 = 0.95;
/// How often the user hears how far it is.
const NEWS: Duration = Duration::from_millis(150);

/// A larger version of a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Upscaled {
    pub how: Upscaler,
    pub size: (u32, u32),
}

impl Upscaled {
    /// What the photo has by itself.
    fn own_size(&self) -> (u32, u32) {
        let times = self.how.times();
        (self.size.0 / times, self.size.1 / times)
    }

    fn name(&self, photo: u32) -> String {
        let (width, height) = self.size;
        format!("{photo}-{}-{width}x{height}.jpg", self.how.id())
    }

    fn parse(name: &str) -> Option<(u32, Self)> {
        let mut parts = name.strip_suffix(".jpg")?.split('-');
        let photo = parts.next()?.parse().ok()?;
        let how = Upscaler::of(parts.next()?)?;
        let (width, height) = parts.next()?.split_once('x')?;
        let size = (width.parse().ok()?, height.parse().ok()?);
        let one = Self { how, size };
        (one.name(photo) == name).then_some((photo, one))
    }
}

/// How far it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Upscaling {
    pub photo: u32,
    /// How much of this photo is done, from 0 to 1.
    pub part: f32,
    /// How many photos are, and how many it will be.
    pub done: u32,
    pub total: u32,
}

pub struct Upscales {
    dir: PathBuf,
    /// Nobody holds on to it while a file is read or written.
    kept: Mutex<HashMap<u32, Upscaled>>,
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    queue: VecDeque<(u32, Upscaler)>,
    /// How many the user has asked for since there was nothing to do.
    total: u32,
    doing: Option<(u32, Upscaler)>,
    part: f32,
    /// Nobody wants the one that's being made any more.
    stopped: bool,
    /// Photos that have become larger or smaller since the UI last asked, and their sizes.
    resized: Vec<(u32, (u32, u32))>,
}

impl State {
    fn is_coming(&self, photo: u32) -> bool {
        let doing = self.doing.filter(|_| !self.stopped);
        let mut all = self.queue.iter().chain(&doing);
        all.any(|one| one.0 == photo)
    }

    fn drop_from_queue(&mut self, photos: &[u32]) {
        let before = self.queue.len();
        self.queue.retain(|one| !photos.contains(&one.0));
        self.total -= (before - self.queue.len()) as u32;
    }
}

impl Upscales {
    pub fn open(dir: PathBuf) -> Self {
        let mut kept = HashMap::new();
        // There's no folder before there's something in it.
        for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(UNFINISHED) {
                let _ = fs::remove_file(file.path());
            }
            kept.extend(Upscaled::parse(name));
        }
        Self {
            dir,
            kept: Mutex::new(kept),
            state: Mutex::default(),
            ready: Condvar::new(),
        }
    }

    /// The larger version of a photo, if there's one.
    pub fn of(&self, photo: u32) -> Option<Upscaled> {
        self.kept.lock().unwrap().get(&photo).copied()
    }

    /// The same, and its file.
    pub fn find(&self, photo: u32) -> Option<(PathBuf, Upscaled)> {
        let one = self.of(photo)?;
        Some((self.dir.join(one.name(photo)), one))
    }

    /// Makes these larger, apart from those that already are in just that way. Returns how
    /// many are to come.
    pub fn ask(&self, photos: &[u32], how: Upscaler) -> u32 {
        let is_done = |photo: &u32| self.of(*photo).is_some_and(|one| one.how == how);
        let mut new: Vec<u32> = photos.iter().copied().filter(|p| !is_done(p)).collect();
        let mut state = self.state.lock().unwrap();
        // What was asked last counts.
        state.drop_from_queue(&new);
        let doing = state.doing.filter(|_| !state.stopped);
        new.retain(|photo| doing != Some((*photo, how)));
        state.total += new.len() as u32;
        state.queue.extend(new.iter().map(|photo| (*photo, how)));
        self.ready.notify_all();
        new.len() as u32
    }

    /// Whether any of these is about to become larger.
    pub fn is_coming(&self, photos: &[u32]) -> bool {
        let state = self.state.lock().unwrap();
        photos.iter().any(|photo| state.is_coming(*photo))
    }

    pub fn stop(&self, photos: &[u32]) {
        let mut state = self.state.lock().unwrap();
        state.drop_from_queue(photos);
        state.stopped |= state.doing.is_some_and(|one| photos.contains(&one.0));
    }

    /// Nothing will come of what the user has asked for.
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap();
        state.total -= state.queue.len() as u32;
        state.queue.clear();
    }

    pub fn is_busy(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.doing.is_some() || !state.queue.is_empty()
    }

    pub fn wake(&self) {
        drop(self.state.lock().unwrap());
        self.ready.notify_all();
    }

    pub fn take_resized(&self) -> Vec<(u32, (u32, u32))> {
        std::mem::take(&mut self.state.lock().unwrap().resized)
    }

    /// Goes back to the photos' own pixels, or lets go of photos that aren't there any more
    /// or look different now.
    pub fn forget(&self, photos: &[u32]) {
        self.stop(photos);
        let mut kept = self.kept.lock().unwrap();
        let gone = photos.iter().filter_map(|p| Some((*p, kept.remove(p)?)));
        let gone: Vec<(u32, Upscaled)> = gone.collect();
        drop(kept);
        for (photo, one) in &gone {
            // If that doesn't work, it's back the next time, and can go again.
            let _ = fs::remove_file(self.dir.join(one.name(*photo)));
        }
        let sizes = gone.iter().map(|(photo, one)| (*photo, one.own_size()));
        self.state.lock().unwrap().resized.extend(sizes);
    }

    /// Lets go of those that shouldn't lie around on the disk.
    pub fn check(&self, catalog: &Catalog, photos: &[u32]) -> Result<()> {
        let mut known = photos.to_vec();
        {
            let kept = self.kept.lock().unwrap();
            known.retain(|photo| kept.contains_key(photo));
        }
        for photo in known {
            if is_private(catalog, photo)? {
                self.forget(&[photo]);
            }
        }
        Ok(())
    }

    fn progress(&self) -> Option<Upscaling> {
        let state = self.state.lock().unwrap();
        let (photo, _) = state.doing.filter(|_| !state.stopped)?;
        Some(Upscaling {
            photo,
            part: state.part,
            done: state.total.saturating_sub(state.queue.len() as u32 + 1),
            total: state.total,
        })
    }

    /// Waits for the next one. There's none once the library closes.
    fn next(&self, shared: &Shared) -> Option<(u32, Upscaler)> {
        let mut state = self.state.lock().unwrap();
        loop {
            if shared.closing() {
                return None;
            }
            // Not from the disk, as the UI may be waiting for this.
            let model = shared.status.lock().unwrap().model(Model::Upscalers);
            if !state.queue.is_empty() && model == Readiness::Ready {
                state.doing = state.queue.pop_front();
                (state.part, state.stopped) = (0.0, false);
                return state.doing;
            }
            state = self.ready.wait(state).unwrap();
        }
    }

    /// Says how much is done. Returns whether to go on.
    fn go_on(&self, part: f32) -> bool {
        let mut state = self.state.lock().unwrap();
        state.part = part;
        !state.stopped
    }

    /// Returns whether it was stopped, and whether that was the last one.
    fn finish(&self) -> (bool, bool) {
        let mut state = self.state.lock().unwrap();
        state.doing = None;
        if state.queue.is_empty() {
            state.total = 0;
        }
        (state.stopped, state.queue.is_empty())
    }

    /// Writes a larger version, which takes the place of another one. `check` says at the
    /// last moment whether it's still right, and nothing may change as long as what it
    /// returns is there.
    fn keep<T>(
        &self,
        photo: u32,
        one: Upscaled,
        jpeg: &[u8],
        check: impl FnOnce() -> Result<T>,
    ) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut file = tempfile::Builder::new()
            .prefix(UNFINISHED)
            .tempfile_in(&self.dir)?;
        file.write_all(jpeg)?;
        let _unchanged = check()?;
        // Whoever looks for it finds all of it or nothing.
        file.persist(self.dir.join(one.name(photo)))?;
        let before = self.kept.lock().unwrap().insert(photo, one);
        if let Some(before) = before.filter(|before| *before != one) {
            let _ = fs::remove_file(self.dir.join(before.name(photo)));
        }
        self.state.lock().unwrap().resized.push((photo, one.size));
        Ok(())
    }
}

/// Whether a photo is only in clouds, and hidden or in the trash there. Nothing of it stays
/// on the disk.
fn is_private(catalog: &Catalog, photo: u32) -> Result<bool> {
    let spots = catalog.spots(photo)?;
    let hidden = spots.iter().any(|spot| spot.hidden || spot.trashed);
    Ok(hidden && spots.iter().all(|spot| spot.in_cloud))
}

pub fn run(shared: &Shared) {
    priority::loading();
    let upscales = &shared.upscales;
    let mut enlarger = None;
    let (mut problem, mut failed) = (None, 0);
    while let Some((photo, how)) = upscales.next(shared) {
        tell(shared);
        let done = upscale(shared, &mut enlarger, photo, how);
        let (stopped, last) = upscales.finish();
        if let Err(error) = done
            && !stopped
        {
            failed += 1;
            problem.get_or_insert(error);
        }
        if last {
            enlarger = None;
            if let Some(error) = problem.take() {
                shared.report(&error.context(match failed {
                    1 => "A photo couldn't be upscaled".to_owned(),
                    failed => format!("{failed} photos couldn't be upscaled"),
                }));
            }
            failed = 0;
        }
        tell(shared);
    }
}

fn tell(shared: &Shared) {
    // Nobody may hold on to the status while asking for this.
    let now = shared.upscales.progress();
    shared.status.lock().unwrap().upscale = now;
    (shared.changed)();
}

fn upscale(
    shared: &Shared,
    enlarger: &mut Option<Enlarger>,
    photo: u32,
    how: Upscaler,
) -> Result<()> {
    let started = Instant::now();
    let files = {
        let catalog = shared.catalog.lock().unwrap();
        ensure!(
            !is_private(&catalog, photo)?,
            "nothing stays on the disk of photos that are only in the cloud, and hidden there"
        );
        catalog.files(photo)?
    };
    let original = transfers::original(shared, photo)?;
    let pixels = media::open(&original.file, pica_edit::LARGEST)?.pixels;
    let size = (pixels.width, pixels.height);
    if shared.on_drive(&files).is_none() {
        // For seeing what it was like before, without getting it again.
        let bytes = fs::read(&original.file)?;
        shared
            .closeups
            .keep_original(&files[0], &bytes, shared.room());
    }
    drop(original);

    let enlarger = match enlarger {
        Some(enlarger) if enlarger.how() == how => enlarger,
        other => other.insert(Enlarger::open(&shared.models.folder, how)?),
    };
    let mut told = Instant::now();
    let larger = enlarger.enlarge(&pixels, |part| {
        let go_on = shared.upscales.go_on(part);
        if told.elapsed() > NEWS {
            told = Instant::now();
            tell(shared);
        }
        go_on && !shared.closing()
    })?;
    drop(pixels);
    let one = Upscaled {
        how,
        size: (larger.width, larger.height),
    };
    let jpeg = media::encode(larger, QUALITY)?;
    let bytes = jpeg.len() as u64;
    ensure!(
        shared.room() > SPARE + bytes,
        "there isn't enough room on the disk"
    );
    shared.upscales.keep(photo, one, &jpeg, || {
        let catalog = shared.catalog.lock().unwrap();
        let same = catalog.files(photo)? == files && !is_private(&catalog, photo)?;
        ensure!(same, "the photo has changed meanwhile");
        ensure!(shared.upscales.go_on(1.0), "stopped");
        Ok(catalog)
    })?;
    let words = format!(
        "{}, {} × {} became {} × {}",
        shared.name_of(files[0].0, &files[0].1),
        size.0,
        size.1,
        one.size.0,
        one.size.1
    );
    let line = Line::new(Topic::App, "Upscale", words).bytes(bytes);
    shared.stats.log.add(line.took(started.elapsed()));
    Ok(())
}

impl Shared {
    /// The pixels of a photo, from its larger version if there's one. `original` is its own
    /// file. They're made smaller if their longest side is over a limit.
    pub fn best_pixels(
        &self,
        photo: u32,
        original: &Path,
        longest: u32,
    ) -> Result<pica_edit::Pixels> {
        let larger = self.upscales.find(photo);
        let larger = larger.and_then(|(file, _)| media::open(&file, longest).ok());
        let opened = larger.map_or_else(|| media::open(original, longest), Ok)?;
        Ok(opened.pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Upscaled = Upscaled {
        how: Upscaler::Restore,
        size: (800, 600),
    };

    #[test]
    fn larger_versions_are_found_again() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("upscaled");
        let upscales = Upscales::open(dir.clone());
        assert!(!dir.exists() && upscales.find(7).is_none());
        upscales.keep(7, ONE, b"first", || Ok(())).unwrap();
        upscales.keep(8, ONE, b"other", || Ok(())).unwrap();
        let late = upscales.keep::<()>(9, ONE, b"late", || anyhow::bail!("gone"));
        assert!(late.is_err());
        let two = Upscaled {
            how: Upscaler::RestoreMore,
            size: (1600, 1200),
        };
        upscales.keep(7, two, b"second", || Ok(())).unwrap();
        fs::write(dir.join("unfinished1"), "half").unwrap();
        fs::write(dir.join("7-else-800x600.jpg"), "from a later Pica").unwrap();

        let upscales = Upscales::open(dir.clone());
        let (file, found) = upscales.find(7).unwrap();
        assert_eq!((fs::read(file).unwrap(), found), (b"second".to_vec(), two));
        assert!(upscales.find(9).is_none());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        assert_eq!(upscales.take_resized(), []);
        upscales.forget(&[7, 9]);
        assert!(upscales.find(7).is_none() && upscales.find(8).is_some());
        assert_eq!(upscales.take_resized(), [(7, (400, 300))]);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn what_was_asked_last_counts() {
        let temp = tempfile::tempdir().unwrap();
        let upscales = Upscales::open(temp.path().into());
        upscales.keep(1, ONE, b"", || Ok(())).unwrap();
        // One is larger already, and in another way it's something else.
        assert_eq!(upscales.ask(&[1, 2, 3], Upscaler::Restore), 2);
        assert_eq!(upscales.ask(&[1, 3], Upscaler::Careful), 2);
        {
            let mut state = upscales.state.lock().unwrap();
            let queue: Vec<u32> = state.queue.iter().map(|one| one.0).collect();
            assert_eq!((queue, state.total), (vec![2, 1, 3], 3));
            state.doing = state.queue.pop_front();
        }
        assert_eq!(upscales.ask(&[2], Upscaler::Restore), 0);
        assert!(upscales.go_on(0.5));
        let now = upscales.progress().unwrap();
        assert_eq!((now.photo, now.part, now.done, now.total), (2, 0.5, 0, 3));
        upscales.stop(&[2, 3]);
        assert!(!upscales.go_on(0.6) && upscales.progress().is_none());
        assert!(upscales.is_coming(&[1, 2]) && !upscales.is_coming(&[2, 3]));
        assert_eq!(upscales.finish(), (true, false));
        upscales.clear();
        assert!(!upscales.is_busy());
        assert_eq!(upscales.state.lock().unwrap().total, 1);
    }
}
