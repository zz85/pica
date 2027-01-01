//! Describes photos in a sentence, one after another, when the user asks for it.

use crate::{
    edits,
    library::{Progress, Shared},
    log::{Line, Topic},
    priority,
};
use anyhow::Result;
use pica_models::{Writer, files::Model};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// Leaves some of the Mac to everything else.
const THREADS: usize = 6;
/// The model takes more than a gigabyte of memory.
const KEPT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Captions {
    state: Mutex<State>,
    ready: Condvar,
}

#[derive(Default)]
struct State {
    /// Those that the user has asked for, and how many there were.
    queue: VecDeque<u32>,
    total: u32,
    /// The one that the user is looking at, if nobody has described it. It comes
    /// first, and only as long as they do.
    now: Option<u32>,
    /// The one that's being described, and whether it's from the queue.
    doing: Option<(u32, bool)>,
    /// Trying again wouldn't help.
    failed: HashSet<u32>,
    /// The model can't be opened. Nothing happens until the user asks again.
    broken: bool,
}

impl State {
    /// Whether somebody still wants to know what it's doing.
    fn is_wanted(&self) -> bool {
        match self.doing {
            Some((_, true)) => self.total > 0,
            Some((photo, false)) => self.now == Some(photo),
            None => false,
        }
    }
}

impl Captions {
    /// Describes these photos, or stops if that's what it's already doing. Returns
    /// how many of them are to come.
    pub fn toggle(&self, photos: &[u32]) -> u32 {
        let mut state = self.state.lock().unwrap();
        let mut known: HashSet<u32> = state.queue.iter().copied().collect();
        known.extend(state.doing.filter(|doing| doing.1).map(|doing| doing.0));
        let new: Vec<u32> = photos
            .iter()
            .copied()
            .filter(|p| !known.contains(p))
            .collect();
        if new.is_empty() {
            state.queue.clear();
            state.total = 0;
            return 0;
        }
        state.total += new.len() as u32;
        state.broken = false;
        for photo in &new {
            state.failed.remove(photo);
        }
        let count = new.len() as u32;
        state.queue.extend(new);
        self.ready.notify_all();
        count
    }

    /// Describes the photo that the user is looking at.
    pub fn look_at(&self, photo: Option<u32>) {
        let mut state = self.state.lock().unwrap();
        let photo = photo.filter(|photo| !state.failed.contains(photo));
        if state.now != photo {
            state.now = photo;
            self.ready.notify_all();
        }
    }

    pub fn is_busy(&self) -> bool {
        let state = self.state.lock().unwrap();
        let has_more = state.now.is_some() || !state.queue.is_empty();
        state.doing.is_some() || has_more && !state.broken
    }

    pub fn wake(&self) {
        drop(self.state.lock().unwrap());
        self.ready.notify_all();
    }

    fn progress(&self) -> Option<Progress> {
        let state = self.state.lock().unwrap();
        let left = state.queue.len() as u32 + state.doing.is_some_and(|doing| doing.1) as u32;
        (state.total > 0 && left > 0).then(|| Progress {
            name: String::new(),
            done: state.total - left.min(state.total),
            total: state.total,
            failed: 0,
        })
    }

    /// The next photo, or none if nobody has wanted one for a while.
    fn next(&self, shared: &Shared, is_open: bool) -> Option<u32> {
        let started = Instant::now();
        let mut state = self.state.lock().unwrap();
        loop {
            if shared.closing() {
                return None;
            }
            if !state.broken && shared.models.is_ready(Model::Captions) {
                state.doing = match state.now {
                    Some(photo) => Some((photo, false)),
                    None => state.queue.pop_front().map(|photo| (photo, true)),
                };
            }
            if let Some((photo, _)) = state.doing {
                return Some(photo);
            }
            state = match is_open.then(|| KEPT.saturating_sub(started.elapsed())) {
                Some(Duration::ZERO) => return None,
                Some(left) => self.ready.wait_timeout(state, left).unwrap().0,
                None => self.ready.wait(state).unwrap(),
            };
        }
    }

    fn finish(&self, photo: u32, failed: bool) {
        let mut state = self.state.lock().unwrap();
        if state.is_wanted() && failed {
            state.failed.insert(photo);
        }
        state.doing = None;
        if state.now == Some(photo) {
            state.now = None;
        }
        if state.queue.is_empty() {
            state.total = 0;
        }
    }
}

pub fn run(shared: &Shared) {
    priority::background();
    let captions = &shared.captions;
    let mut writer = None;
    while !shared.closing() {
        let Some(photo) = captions.next(shared, writer.is_some()) else {
            writer = None;
            continue;
        };
        let tell = || {
            shared.status.lock().unwrap().describe = captions.progress();
            (shared.changed)();
        };
        tell();
        let done = describe(shared, &mut writer, photo);
        let wanted = captions.state.lock().unwrap().is_wanted();
        captions.finish(photo, done.is_err());
        if let Err(error) = done
            && wanted
        {
            if writer.is_none() {
                // It would be the same for every photo.
                *captions.state.lock().unwrap() = State {
                    broken: true,
                    ..State::default()
                };
                shared.report(&error.context("Pica can't describe your photos"));
            } else {
                let line = Line::new(Topic::Problem, "Describe", format!("{error:#}"));
                shared.stats.log.add(line);
            }
        }
        tell();
    }
}

fn describe(shared: &Shared, writer: &mut Option<Writer>, photo: u32) -> Result<()> {
    if shared.catalog.lock().unwrap().caption(photo)?.is_some() {
        return Ok(());
    }
    let started = Instant::now();
    let writer = match writer {
        Some(writer) => writer,
        none => none.insert(Writer::open(&shared.models.folder, THREADS)?),
    };
    let place = |photo| -> Result<_> { Ok(shared.catalog.lock().unwrap().thumbs(photo)?.0) };
    let before = place(photo)?;
    let picture = edits::small(shared, photo)?;
    let go_on = || !shared.closing() && shared.captions.state.lock().unwrap().is_wanted();
    let caption = writer.describe(&picture, go_on)?;
    let catalog = shared.catalog.lock().unwrap();
    // The picture may have been replaced meanwhile.
    if catalog.thumbs(photo)?.0 == before {
        catalog.set_caption(photo, &caption)?;
    }
    drop(catalog);
    let line = Line::new(Topic::App, "Describe", caption.text);
    shared.stats.log.add(line.took(started.elapsed()));
    Ok(())
}
