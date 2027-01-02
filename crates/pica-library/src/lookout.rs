//! Goes through photos in the background as they come in. What it looks for is up to
//! others: things in [`sight`](crate::sight), people in [`faces`](crate::faces).

use crate::{library::Shared, media, priority, thumbs::Place};
use anyhow::{Context as _, Result};
use pica_edit::Pixels;
use rayon::{ThreadPool, prelude::*};
use std::{
    collections::HashSet,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// How many photos are looked at together. More take more memory, but no less time.
pub const BATCH: usize = 8;
pub const THREADS: usize = 4;
/// Photos come in one after another, so this waits for some more.
const PATIENCE: Duration = Duration::from_millis(400);
/// Models take a lot of memory, so they go when nobody has needed them for so long.
const KEPT: Duration = Duration::from_secs(90);

#[derive(Default)]
pub struct Lookout {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    /// There may be photos that nobody has looked at yet.
    needed: bool,
    busy: bool,
    /// These can't be opened.
    failed: HashSet<u32>,
    /// When somebody last asked a model something else, if it's still there.
    asked: Option<Instant>,
}

pub enum Next {
    Look,
    /// Nothing was needed for a while.
    Rest,
    Close,
}

impl Lookout {
    /// There's a new thumbnail, or the model.
    pub fn look_again(&self) {
        self.look_again_at(&[]);
    }

    /// These photos look different now.
    pub fn look_again_at(&self, photos: &[u32]) {
        let mut state = self.state.lock().unwrap();
        for photo in photos {
            state.failed.remove(photo);
        }
        state.needed = true;
        self.ready.notify_all();
    }

    pub fn wake(&self) {
        drop(self.state.lock().unwrap());
        self.ready.notify_all();
    }

    /// Whether photos are being looked at, or would be with a model.
    pub fn is_busy(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.needed || state.busy
    }

    /// Whether a photo can't be opened.
    pub fn has_failed(&self, photo: u32) -> bool {
        self.state.lock().unwrap().failed.contains(&photo)
    }

    /// Somebody has asked a model something, so it stays for a while.
    pub fn asked(&self) {
        self.state.lock().unwrap().asked = Some(Instant::now());
        self.ready.notify_all();
    }

    /// Waits until there's something to do. `is_open` says whether there's a model
    /// that could go.
    pub fn wait(&self, shared: &Shared, is_open: bool) -> Next {
        let started = Instant::now();
        let mut state = self.state.lock().unwrap();
        state.busy = false;
        while !shared.closing() && !state.needed {
            let since = state.asked.max(is_open.then_some(started));
            state = match since.map(|since| KEPT.saturating_sub(since.elapsed())) {
                Some(Duration::ZERO) => {
                    state.asked = None;
                    return Next::Rest;
                }
                Some(left) => self.ready.wait_timeout(state, left).unwrap().0,
                None => self.ready.wait(state).unwrap(),
            };
        }
        let started = Instant::now();
        while !shared.closing() && started.elapsed() < PATIENCE {
            state = self.ready.wait_timeout(state, PATIENCE).unwrap().0;
        }
        if shared.closing() {
            return Next::Close;
        }
        (state.needed, state.busy) = (false, true);
        Next::Look
    }

    /// Says that it has seen everything there was, for whoever is waiting.
    pub fn done(&self) {
        self.state.lock().unwrap().busy = false;
    }

    /// The photos to look at: those that are shown, have a thumbnail, and aren't
    /// known. The newest are at the end.
    pub fn todo(&self, shared: &Shared, is_known: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut todo: Vec<(i64, u32)> = {
            let columns = shared.columns.read().unwrap();
            let all = columns.taken.iter().copied().zip(0..);
            all.filter(|(_, photo)| columns.shown[*photo as usize] && !is_known(*photo))
                .collect()
        };
        let failed = &self.state.lock().unwrap().failed;
        todo.retain(|(_, photo)| shared.thumbs.has(*photo) && !failed.contains(photo));
        todo.sort_unstable();
        todo.into_iter().map(|(_, photo)| photo).collect()
    }

    /// Opens the thumbnails of photos, as the camera saw them, whatever the user has
    /// done since. Leaves out those that can't be opened. Before anything is said about
    /// a photo, its place has to be compared: it may have another picture by then.
    pub fn open(&self, shared: &Shared, threads: &ThreadPool, photos: &[u32]) -> Result<Opened> {
        let places: Vec<_> = {
            let reader = shared.reader.lock().unwrap();
            let place = |photo: &u32| Ok((*photo, reader.thumbs(*photo)?.0));
            photos.iter().map(place).collect::<Result<_>>()?
        };
        let open = |(photo, place): &(u32, Option<Place>)| {
            let opened = place.context("no thumbnail").and_then(|place| {
                let jpeg = shared.thumbs.read_at(place)?;
                Ok((place, media::open_thumb(&jpeg)?))
            });
            (*photo, opened)
        };
        let opened: Vec<_> = threads.install(|| places.par_iter().map(open).collect());
        let mut there = Vec::with_capacity(opened.len());
        let mut pictures = Vec::with_capacity(opened.len());
        for (photo, opened) in opened {
            match opened {
                Ok((place, picture)) => {
                    there.push((photo, place));
                    pictures.push(picture);
                }
                Err(_) => _ = self.state.lock().unwrap().failed.insert(photo),
            }
        }
        Ok((there, pictures))
    }
}

/// Photos with the place of their thumbnails, and those.
pub type Opened = (Vec<(u32, Place)>, Vec<Pixels>);

/// Threads that leave the Mac to everything else.
pub fn threads() -> Result<ThreadPool> {
    let threads = rayon::ThreadPoolBuilder::new()
        .num_threads(THREADS)
        .start_handler(|_| priority::background());
    Ok(threads.build()?)
}
