//! Knows what's in photos: which have a dog, which look like another one, and which
//! fit what somebody is looking for.
//!
//! A model says what each photo means, as 768 numbers. That's done once, from the
//! thumbnail, and kept in a file. Everything else only compares those numbers, which
//! takes a few hundredths of a second for a very large library.

use crate::{
    library::{Progress, Shared},
    lookout::{self, BATCH, Lookout, Next, THREADS},
    priority,
    slots::{SEGMENT, Slots},
    system::HAS_VISION,
};
use anyhow::Result;
use pica_cloud::Kind;
use pica_models::{Alike, Eye, Meaning, Phrase, Reader, THINGS, files::Model};
use rayon::prelude::*;
use std::{
    path::Path,
    sync::{Mutex, RwLock},
    time::{Duration, Instant},
};

/// How often a page of things changes while there are many photos to look at.
const NEWS: Duration = Duration::from_secs(4);
/// The user only hears about more photos than this.
const MANY: usize = 200;

/// How well words have to fit a photo to find it. It's less than for
/// [`THINGS`](pica_models::THINGS), because somebody looks at what's found, and the
/// best comes first.
const FITS: f32 = 3.5;
/// The same for photos like another one.
const LIKE: f32 = 0.35;
/// Nobody looks at more.
const MOST: usize = 500;

const KIND: &[u8; 8] = b"PICASEE1";
/// What's known of each photo, as below, and then what it means.
const COLUMNS: [usize; 2] = [8, Meaning::SIZE];
/// Somebody has looked at it. The other bits are for the things in it.
const SEEN: u64 = 1 << 63;

pub struct Sight {
    store: Slots,
    /// The first column of the store.
    known: RwLock<Vec<u64>>,
    pub lookout: Lookout,
    /// The one that reads what people look for.
    reader: Mutex<Option<Reader>>,
}

impl Sight {
    pub fn open(path: &Path) -> Result<Self> {
        let store = Slots::open(path, KIND, &COLUMNS)?;
        let segments = 0..store.room() / SEGMENT;
        let known = segments.flat_map(|segment| {
            let first = segment * SEGMENT;
            let all = store.run(0, first..first + SEGMENT).unwrap_or_default();
            let (all, _) = all.as_chunks::<8>();
            all.iter().map(|bytes| u64::from_le_bytes(*bytes))
        });
        Ok(Self {
            known: RwLock::new(known.collect()),
            store,
            lookout: Lookout::default(),
            reader: Mutex::default(),
        })
    }

    fn meaning(&self, photo: u32) -> Option<[i8; Meaning::SIZE]> {
        let (all, _) = self.store.get(1, photo)?.as_chunks::<{ Meaning::SIZE }>();
        Some(all.first()?.map(|byte| byte as i8))
    }

    /// What a photo means, if somebody has looked at it.
    pub fn seen(&self, photo: u32) -> Option<[i8; Meaning::SIZE]> {
        self.meaning(photo).filter(|_| self.has_seen(photo))
    }

    /// Looks for things again if Pica knows others now.
    fn update(&self) -> Result<()> {
        let version = pica_models::version();
        if self.store.note()? == version {
            return Ok(());
        }
        let mut known = self.known.write().unwrap();
        known.par_iter_mut().enumerate().for_each(|(photo, known)| {
            if *known & SEEN != 0 {
                let meaning = self.meaning(photo as u32).unwrap_or([0; _]);
                *known = SEEN | pica_models::things(&meaning);
            }
        });
        for (first, all) in (0..).step_by(4096).zip(known.chunks(4096)) {
            let bytes: Vec<u8> = all.iter().flat_map(|known| known.to_le_bytes()).collect();
            self.store.write(0, first, &bytes)?;
        }
        self.store.set_note(version)
    }

    fn know(&self, photo: u32, meaning: &Meaning) -> Result<()> {
        let known = SEEN | pica_models::things(&meaning.0);
        self.store.write(1, photo, &meaning.0.map(|n| n as u8))?;
        self.store.write(0, photo, &known.to_le_bytes())?;
        let mut all = self.known.write().unwrap();
        if all.len() <= photo as usize {
            all.resize(photo as usize + 1, 0);
        }
        all[photo as usize] = known;
        Ok(())
    }

    /// Photos that are gone or look different now, or whose number was another's.
    pub fn forget(&self, photos: &[u32]) -> Result<()> {
        let mut all = self.known.write().unwrap();
        for &photo in photos {
            if let Some(known) = all.get_mut(photo as usize).filter(|known| **known != 0) {
                *known = 0;
                self.store.write(0, photo, &[0; 8])?;
            }
        }
        drop(all);
        self.lookout.look_again_at(photos);
        Ok(())
    }

    pub fn has_seen(&self, photo: u32) -> bool {
        let known = self.known.read().unwrap();
        known.get(photo as usize).is_some_and(|known| *known != 0)
    }

    /// The numbers of the things in a photo.
    pub fn things(&self, photo: u32) -> Vec<u8> {
        let known = self.known.read().unwrap();
        let known = known.get(photo as usize).copied().unwrap_or(0);
        let all = 0..THINGS.len() as u8;
        all.filter(|number| known & 1 << number != 0).collect()
    }

    /// For each thing, which of these photos have it.
    pub fn with_things(&self, among: impl Fn(u32) -> bool) -> Vec<Vec<u32>> {
        let mut all = vec![Vec::new(); THINGS.len()];
        for (photo, known) in (0..).zip(self.known.read().unwrap().iter()) {
            let mut left = *known & !SEEN;
            if left == 0 || !among(photo) {
                continue;
            }
            while left != 0 {
                if let Some(photos) = all.get_mut(left.trailing_zeros() as usize) {
                    photos.push(photo);
                }
                left &= left - 1;
            }
        }
        all
    }

    /// The photos that something fits best, the best first.
    fn best(
        &self,
        among: impl Fn(u32) -> bool + Sync,
        least: f32,
        fits: impl Fn(&[i8; Meaning::SIZE]) -> f32 + Sync,
    ) -> Vec<u32> {
        const CHUNK: usize = 1024;
        let known = self.known.read().unwrap();
        let look = |(chunk, known): (usize, &[u64])| {
            let first = (chunk * CHUNK) as u32;
            let mut found = Vec::new();
            for (photo, known) in (first..).zip(known) {
                if *known & SEEN == 0 || !among(photo) {
                    continue;
                }
                let how = self
                    .meaning(photo)
                    .map_or(f32::MIN, |meaning| fits(&meaning));
                if how >= least {
                    found.push((how, photo));
                }
            }
            found
        };
        let chunks = known.par_chunks(CHUNK).enumerate();
        let mut found: Vec<(f32, u32)> = chunks.flat_map_iter(look).collect();
        found.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
        found.truncate(MOST);
        found.into_iter().map(|(_, photo)| photo).collect()
    }

    /// Photos that a phrase fits, the best first.
    pub fn find(
        &self,
        folder: &Path,
        words: &str,
        among: impl Fn(u32) -> bool + Sync,
    ) -> Result<Vec<u32>> {
        let meaning = {
            let mut reader = self.reader.lock().unwrap();
            let reader = match &mut *reader {
                Some(reader) => reader,
                none => none.insert(Reader::open(folder, THREADS)?),
            };
            reader.read(words)?
        };
        // So that somebody closes it.
        self.lookout.asked();
        let phrase = Phrase::new(meaning);
        Ok(self.best(among, FITS, |photo| phrase.fits(photo)))
    }

    /// Photos that look like another one, which comes first. None if nobody has
    /// looked at that yet.
    pub fn alike(&self, photo: u32, among: impl Fn(u32) -> bool + Sync) -> Option<Vec<u32>> {
        let meaning = self.seen(photo)?;
        let alike = Alike::new(meaning);
        let others = |other: u32| other != photo && among(other);
        let mut found = self.best(others, LIKE, |other| alike.with(other));
        found.insert(0, photo);
        Some(found)
    }
}

pub fn run(shared: &Shared) {
    priority::background();
    let sight = &shared.sight;
    let threads = match lookout::threads() {
        Ok(threads) => threads,
        Err(error) => return shared.report(&error),
    };
    if let Err(error) = sight.update() {
        shared.report(&error);
    }
    sight.lookout.look_again();
    let mut eye = None;
    loop {
        match sight.lookout.wait(shared, eye.is_some()) {
            Next::Look if !shared.models.is_ready(Model::Sight) => {}
            Next::Look => {
                let looked = look(shared, &threads, &mut eye);
                if let Err(error) = looked {
                    eye = None;
                    shared.report(&error.context("Pica can't look into your photos"));
                }
                {
                    let mut status = shared.status.lock().unwrap();
                    status.recognize = None;
                    if !HAS_VISION {
                        status.look = None;
                    }
                }
                // Before this rests, or it would seem that there's no more to come.
                shared.glances.look_again();
                sight.lookout.done();
                (shared.changed)();
            }
            Next::Rest => {
                eye = None;
                *sight.reader.lock().unwrap() = None;
            }
            Next::Close => return,
        }
    }
}

fn look(shared: &Shared, threads: &rayon::ThreadPool, eye: &mut Option<Eye>) -> Result<()> {
    let sight = &shared.sight;
    let mut todo = sight.lookout.todo(shared, |photo| sight.has_seen(photo));
    let mut progress = Progress {
        name: String::new(),
        done: 0,
        total: todo.len() as u32,
        failed: 0,
    };
    if todo.is_empty() {
        return Ok(());
    }
    let eye = match eye {
        Some(eye) => eye,
        none => none.insert(Eye::open(&shared.models.folder, THREADS)?),
    };
    let mut told = Instant::now();
    while !todo.is_empty() && !shared.closing() {
        let ahead = shared.glances.take_ahead();
        if !ahead.is_empty() {
            // Stays in order otherwise, so the newest of both still come first.
            todo.sort_by_key(|photo| ahead.contains(photo));
        }
        let photos = todo.split_off(todo.len().saturating_sub(BATCH));
        look_at(shared, threads, eye, &photos)?;
        progress.done += photos.len() as u32;
        tell(shared, &progress);
        if told.elapsed() > NEWS || todo.is_empty() {
            shared.show_kind(Kind::Thing);
            shared.glances.look_again();
            told = Instant::now();
        }
    }
    Ok(())
}

/// Says how far it is, if anybody waits for it or it's long.
fn tell(shared: &Shared, progress: &Progress) {
    let is_awaited = !HAS_VISION && shared.glances.is_on();
    {
        let mut status = shared.status.lock().unwrap();
        if is_awaited {
            (status.look, status.recognize) = (Some(progress.clone()), None);
        } else if progress.total as usize > MANY {
            status.recognize = Some(progress.clone());
        } else {
            return;
        }
    }
    (shared.changed)();
}

fn look_at(
    shared: &Shared,
    threads: &rayon::ThreadPool,
    eye: &mut Eye,
    photos: &[u32],
) -> Result<()> {
    let (there, pictures) = shared.sight.lookout.open(shared, threads, photos)?;
    if pictures.is_empty() {
        return Ok(());
    }
    let meanings = eye.look(&pictures)?;
    // Nobody can replace a picture meanwhile.
    let catalog = shared.catalog.lock().unwrap();
    for ((photo, place), meaning) in there.into_iter().zip(&meanings) {
        // If somebody did before, it's up again.
        if catalog.thumbs(photo)?.0 == Some(place) {
            shared.sight.know(photo, meaning)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_seen_is_kept() {
        let path = std::env::temp_dir().join(format!("pica-sight-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // Any numbers do, as long as they point somewhere else.
        let meaning = |at: usize| {
            let mut all = [0; Meaning::SIZE];
            all[at * 100..][..100].fill(100);
            Meaning(all)
        };
        let photos = [3, SEGMENT + 5, SEGMENT + 6];
        {
            let sight = Sight::open(&path).unwrap();
            sight.update().unwrap();
            assert!(!sight.has_seen(3) && sight.alike(3, |_| true).is_none());
            for (at, photo) in photos.into_iter().enumerate() {
                sight.know(photo, &meaning(at / 2)).unwrap();
            }
        }
        let sight = Sight::open(&path).unwrap();
        assert_eq!(sight.store.note().unwrap(), pica_models::version());
        assert!(photos.iter().all(|photo| sight.has_seen(*photo)));
        assert!(!sight.has_seen(4) && !sight.has_seen(5 * SEGMENT));
        let alike = |photo| sight.alike(photo, |_| true).unwrap();
        assert_eq!(alike(3), [3, SEGMENT + 5]);
        assert_eq!(alike(SEGMENT + 6), [SEGMENT + 6]);
        assert_eq!(sight.alike(3, |photo| photo < 9).unwrap(), [3]);

        // Another version of Pica knew other things.
        let things = sight.known.read().unwrap()[3];
        sight.store.write(0, 3, &(SEEN | 5).to_le_bytes()).unwrap();
        sight.store.set_note(1).unwrap();
        drop(sight);
        let sight = Sight::open(&path).unwrap();
        assert_eq!(sight.known.read().unwrap()[3], SEEN | 5);
        sight.update().unwrap();
        assert_eq!(sight.known.read().unwrap()[3], things);

        sight.forget(&[3, 4, 9 * SEGMENT]).unwrap();
        drop(sight);
        let sight = Sight::open(&path).unwrap();
        assert!(!sight.has_seen(3) && sight.has_seen(SEGMENT + 5));
        std::fs::remove_file(path).unwrap();
    }
}
