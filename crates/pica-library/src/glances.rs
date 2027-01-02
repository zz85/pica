//! Looks at photos once the user wants to know which could go: what each is worth,
//! and whether it's the same picture as another one. Those taken at the same time
//! come first, and all others only if somebody asks for them.
//!
//! Thumbnails are enough for that, so photos that are only in the cloud take part
//! as soon as they have a preview. Everything found out is saved.

use crate::{
    catalog::Catalog,
    edits,
    glance::{self, Glance, Hearsay},
    library::{Progress, Shared},
    media,
    models::Readiness,
    priority,
    similar::{SAME, Sketch},
    system::HAS_VISION,
    view::Looks,
};
use anyhow::{Context as _, Result};
use pica_models::files::Model;
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{Condvar, Mutex, RwLock},
    time::{Duration, Instant},
};

/// Photos to look at before saving what was seen.
const BATCH: usize = 96;
/// Apple's Vision gets no faster with more. See `library-bench glance`.
const THREADS: usize = 3;
/// Photos come in one after another, so this waits for some more.
const PATIENCE: Duration = Duration::from_millis(400);
/// The same pictures are found this often while there are many photos to look at.
const NEWS: Duration = Duration::from_secs(15);
/// Hashes of the same picture differ in no more bits than this.
const NEAR: u32 = 6;
/// Each photo is compared with no more than this many that come after it. Some
/// pictures, such as empty ones, are there hundreds of times.
const MOST: usize = 24;
/// How far apart two dates of the same picture can be, in milliseconds.
pub const MOMENT: i64 = 2000;
/// Some programs mix up time zones, which are this far apart, up to a day.
const ZONE: i64 = 900_000;
const ZONES: i64 = 26 * 3_600_000;

#[derive(Default)]
pub struct Glances {
    state: Mutex<State>,
    ready: Condvar,
    all: RwLock<HashMap<u32, Glance>>,
    /// Pairs of photos that were compared, the lower number first, and whether
    /// they are the same picture.
    doubles: RwLock<HashMap<(u32, u32), bool>>,
}

#[derive(Default)]
struct State {
    /// The user wants to know about every photo.
    all: bool,
    /// Those to look at in any case.
    some: HashSet<u32>,
    /// There may be photos that nobody has looked at yet.
    needed: bool,
    busy: bool,
    urgent: bool,
    /// Those that the user waits for.
    first: Vec<u32>,
    /// The same, for a model that has to look at them before.
    ahead: HashSet<u32>,
    /// Nobody can make anything of these.
    failed: HashSet<u32>,
}

impl State {
    fn is_on(&self) -> bool {
        self.all || !self.some.is_empty()
    }
}

impl Glances {
    pub fn load(&self, catalog: &Catalog) -> Result<()> {
        let glances = catalog.glances()?;
        let doubles = catalog.doubles()?.into_iter();
        self.state.lock().unwrap().needed = true;
        *self.all.write().unwrap() = glances;
        *self.doubles.write().unwrap() = doubles.map(|(a, b, same)| ((a, b), same)).collect();
        Ok(())
    }

    /// Looks at all photos from now on, beginning with these.
    pub fn start(&self, first: Vec<u32>) {
        let mut state = self.state.lock().unwrap();
        if !HAS_VISION {
            state.ahead.extend(&first);
        }
        state.first = first;
        (state.all, state.needed, state.urgent) = (true, true, true);
        self.ready.notify_all();
    }

    /// Looks at these photos, now or once they have a preview.
    pub fn start_with(&self, photos: &[u32]) {
        let mut state = self.state.lock().unwrap();
        let known = state.some.len();
        state.some.extend(photos);
        if state.some.len() > known {
            (state.needed, state.urgent) = (true, true);
            if !HAS_VISION {
                state.ahead.extend(photos);
            }
            self.ready.notify_all();
        }
    }

    /// Photos that the user waits for since somebody last asked. Only if they're of no use
    /// before a model has looked at them.
    pub fn take_ahead(&self) -> HashSet<u32> {
        std::mem::take(&mut self.state.lock().unwrap().ahead)
    }

    /// Whether anybody wants to know what photos are worth.
    pub fn is_on(&self) -> bool {
        self.state.lock().unwrap().is_on()
    }

    /// Somebody has looked for faces in a photo after it was looked at.
    pub fn know_faces(&self, catalog: &Catalog, photo: u32, faces: Option<f32>) -> Result<()> {
        let mut all = self.all.write().unwrap();
        if let Some(glance) = all.get_mut(&photo).filter(|glance| glance.faces != faces) {
            glance.faces = faces;
            catalog.set_glance(photo, glance)?;
        }
        Ok(())
    }

    /// Whether every photo is looked at, and not only some.
    pub fn is_thorough(&self) -> bool {
        self.state.lock().unwrap().all
    }

    /// Whether more may be found out soon.
    pub fn is_busy(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.is_on() && (state.needed || state.busy)
    }

    /// A photo has a thumbnail now.
    pub fn look_again(&self) {
        self.state.lock().unwrap().needed = true;
        self.ready.notify_all();
    }

    pub fn wake(&self) {
        drop(self.state.lock().unwrap());
        self.ready.notify_all();
    }

    /// Photos that are gone, or look different now.
    pub fn forget(&self, photos: &[u32]) {
        if photos.is_empty() {
            return;
        }
        let gone: HashSet<u32> = photos.iter().copied().collect();
        self.all.write().unwrap().retain(|p, _| !gone.contains(p));
        let known = |pair: &(u32, u32)| !gone.contains(&pair.0) && !gone.contains(&pair.1);
        self.doubles.write().unwrap().retain(|pair, _| known(pair));
        let mut state = self.state.lock().unwrap();
        state.failed.retain(|photo| !gone.contains(photo));
        state.needed = true;
        self.ready.notify_all();
    }

    pub fn of(&self, photos: &[u32]) -> Vec<Option<Glance>> {
        let all = self.all.read().unwrap();
        photos.iter().map(|photo| all.get(photo).copied()).collect()
    }

    /// How good photos look, for so many of them, by their number.
    pub fn looks(&self, count: usize) -> Vec<Looks> {
        let mut looks = vec![Looks::Unknown; count];
        for (photo, glance) in self.all.read().unwrap().iter() {
            if let Some(one) = looks.get_mut(*photo as usize) {
                *one = glance.looks();
            }
        }
        looks
    }

    /// Whether nothing more will be found out about a photo that has a thumbnail.
    pub fn is_done(&self, photo: u32) -> bool {
        let seen = self.all.read().unwrap().contains_key(&photo);
        seen || self.state.lock().unwrap().failed.contains(&photo)
    }

    /// Pairs of photos that are the same picture.
    pub fn same(&self) -> Vec<(u32, u32)> {
        let doubles = self.doubles.read().unwrap();
        let same = doubles.iter().filter(|(_, same)| **same);
        same.map(|(pair, _)| *pair).collect()
    }

    fn wait(&self, shared: &Shared) -> bool {
        let mut state = self.state.lock().unwrap();
        while !shared.closing() && !(state.is_on() && state.needed) {
            state = self.ready.wait(state).unwrap();
        }
        let started = Instant::now();
        while !shared.closing() && !state.urgent && started.elapsed() < PATIENCE {
            state = self.ready.wait_timeout(state, PATIENCE).unwrap().0;
        }
        (state.needed, state.urgent, state.busy) = (false, false, true);
        !shared.closing()
    }
}

impl Shared {
    /// Whether more may be found out soon about what photos are worth.
    pub(crate) fn is_looking(&self) -> bool {
        // In this order, as the model tells the others before it rests.
        let has_model = || match self.status.lock().unwrap().model(Model::Sight) {
            Readiness::Missing => false,
            Readiness::Coming(_) => true,
            Readiness::Ready => self.sight.lookout.is_busy(),
        };
        let is_coming = !HAS_VISION && self.glances.is_on() && has_model();
        is_coming || self.glances.is_busy()
    }

    /// What models have said about a photo, if that's needed.
    fn heard(&self, photo: u32) -> Hearsay {
        if HAS_VISION {
            return Hearsay::default();
        }
        Hearsay {
            meaning: self.sight.seen(photo),
            faces: self.faces.clear(photo),
        }
    }
}

pub fn run(shared: &Shared) {
    priority::background();
    let threads = rayon::ThreadPoolBuilder::new()
        .num_threads(THREADS)
        .start_handler(|_| priority::background())
        .build();
    let threads = match threads {
        Ok(threads) => threads,
        Err(error) => return shared.report(&error.into()),
    };
    while shared.glances.wait(shared) {
        let looked = look(shared, &threads);
        if HAS_VISION {
            shared.status.lock().unwrap().look = None;
        }
        shared.glances.state.lock().unwrap().busy = false;
        (shared.changed)();
        if let Err(error) = looked {
            shared.report(&error.context("Pica can't look at your photos"));
        }
    }
}

fn look(shared: &Shared, threads: &rayon::ThreadPool) -> Result<()> {
    let glances = &shared.glances;
    let mut todo: Vec<u32> = {
        let columns = shared.columns.read().unwrap();
        let mut all: Vec<(i64, u32)> = columns.taken.iter().copied().zip(0..).collect();
        all.retain(|(_, photo)| columns.shown[*photo as usize] && shared.thumbs.has(*photo));
        all.sort_unstable();
        all.into_iter().map(|(_, photo)| photo).collect()
    };
    {
        let state = glances.state.lock().unwrap();
        todo.retain(|photo| state.all || state.some.contains(photo));
    }
    todo.retain(|photo| !glances.is_done(*photo));
    if !HAS_VISION {
        // The model comes first, and tells this whenever it has looked at some more.
        let lookout = &shared.sight.lookout;
        let (blind, rest) = todo
            .into_iter()
            .partition(|photo| lookout.has_failed(*photo));
        let blind: Vec<u32> = blind;
        glances.state.lock().unwrap().failed.extend(blind);
        todo = rest;
        todo.retain(|photo| shared.sight.has_seen(*photo));
    }
    let mut progress = Progress {
        name: String::new(),
        done: 0,
        total: todo.len() as u32,
        failed: 0,
    };
    // More may be found than what's new, because it depends on two photos.
    compare(shared, threads)?;
    let mut compared = Instant::now();
    while !todo.is_empty() && !shared.closing() {
        let first = std::mem::take(&mut glances.state.lock().unwrap().first);
        if !first.is_empty() {
            // Stays in order otherwise, so the newest of both still come first.
            let first: HashSet<u32> = first.into_iter().collect();
            todo.sort_by_key(|photo| first.contains(photo));
        }
        if HAS_VISION {
            shared.status.lock().unwrap().look = Some(progress.clone());
            (shared.changed)();
        }
        let batch = todo.split_off(todo.len().saturating_sub(BATCH));
        look_at(shared, threads, &batch)?;
        progress.done += batch.len() as u32;
        if compared.elapsed() > NEWS {
            compare(shared, threads)?;
            compared = Instant::now();
        }
    }
    if progress.total > 0 {
        compare(shared, threads)?;
    }
    Ok(())
}

fn look_at(shared: &Shared, threads: &rayon::ThreadPool, photos: &[u32]) -> Result<()> {
    let places: Vec<_> = {
        let reader = shared.reader.lock().unwrap();
        // As the camera saw them, whatever the user has done since.
        let place = |photo: &u32| Ok((*photo, reader.thumbs(*photo)?.0));
        photos.iter().map(place).collect::<Result<_>>()?
    };
    let look = |(photo, place): &(u32, Option<_>)| {
        let seen = place.context("no thumbnail").and_then(|place| {
            let jpeg = shared.thumbs.read_at(place)?;
            glance::look(&jpeg, &media::open_thumb(&jpeg)?, &shared.heard(*photo))
        });
        (*photo, *place, seen)
    };
    let seen: Vec<_> = threads.install(|| places.par_iter().map(look).collect());
    let mut catalog = shared.catalog.lock().unwrap();
    let known = catalog.transaction(|catalog| {
        let mut known = Vec::with_capacity(seen.len());
        for (photo, place, glance) in &seen {
            // The picture may have been replaced meanwhile. Then it's up again.
            if let Ok(glance) = glance
                && catalog.thumbs(*photo)?.0 == *place
            {
                catalog.set_glance(*photo, glance)?;
                known.push((*photo, *glance));
            }
        }
        Ok(known)
    })?;
    shared.glances.all.write().unwrap().extend(known);
    drop(catalog);
    let failed = seen.iter().filter(|(.., seen)| seen.is_err());
    let mut state = shared.glances.state.lock().unwrap();
    state.failed.extend(failed.map(|(photo, ..)| *photo));
    Ok(())
}

/// Finds the same picture in photos that are in one place.
fn compare(shared: &Shared, threads: &rayon::ThreadPool) -> Result<()> {
    let glances = &shared.glances;
    let undated = shared.reader.lock().unwrap().undated()?;
    let mut list: Vec<Seen> = {
        let columns = shared.columns.read().unwrap();
        let all = glances.all.read().unwrap();
        let full = all.iter().filter(|(_, glance)| !glance.is_flat());
        let seen = |(photo, glance): (&u32, &Glance)| {
            let at = *photo as usize;
            Some(Seen {
                photo: *photo,
                hash: glance.hash,
                taken: (*columns.taken.get(at)?, !undated.contains(photo)),
                places: columns.places[at],
                shape: columns.shapes[at],
            })
        };
        full.filter_map(seen).collect()
    };
    list.sort_unstable_by_key(|seen| (seen.taken.0, seen.photo));
    let new: Vec<(u32, u32)> = {
        let doubles = glances.doubles.read().unwrap();
        let pairs = candidates(&list).into_iter();
        pairs.filter(|pair| !doubles.contains_key(pair)).collect()
    };
    for batch in new.chunks(BATCH) {
        if shared.closing() {
            return Ok(());
        }
        let wanted: HashSet<u32> = batch.iter().flat_map(|(a, b)| [*a, *b]).collect();
        let wanted: Vec<u32> = wanted.into_iter().collect();
        let sketch = |photo: &u32| {
            let small = edits::small(shared, *photo).ok();
            Some((*photo, Sketch::new(&small?)))
        };
        let sketches: HashMap<u32, Sketch> =
            threads.install(|| wanted.par_iter().filter_map(sketch).collect());
        let compare = |&(a, b): &(u32, u32)| {
            let same = sketches.get(&a)?.difference(sketches.get(&b)?) <= SAME;
            Some(((a, b), same))
        };
        let found: Vec<((u32, u32), bool)> = batch.iter().filter_map(compare).collect();
        shared.catalog.lock().unwrap().transaction(|catalog| {
            let save = |((a, b), same): &((u32, u32), bool)| catalog.set_double(*a, *b, *same);
            found.iter().try_for_each(save)
        })?;
        glances.doubles.write().unwrap().extend(found);
    }
    Ok(())
}

/// What tells whether it's worth comparing two photos.
#[derive(Clone, Copy, Debug)]
struct Seen {
    photo: u32,
    hash: u64,
    /// When, and whether a camera says so.
    taken: (i64, bool),
    places: u64,
    shape: f32,
}

impl Seen {
    fn could_be(&self, other: &Self) -> bool {
        // In two places, one is a copy to be glad about.
        self.places & other.places != 0
            && is_same_moment(self.taken, other.taken)
            && is_same_shape(self.shape, other.shape)
            && (self.hash ^ other.hash).count_ones() <= NEAR
    }
}

/// Whether two pictures can be the same shot, going by their dates. A camera's
/// date stays with every copy.
pub fn is_same_moment(one: (i64, bool), other: (i64, bool)) -> bool {
    if !one.1 || !other.1 {
        return true;
    }
    let apart = (one.0 - other.0).abs();
    let over = apart % ZONE;
    apart <= ZONES && over.min(ZONE - over) < MOMENT
}

fn is_same_shape(one: f32, other: f32) -> bool {
    let known = one > 0.0 && other > 0.0;
    !known || (one / other - 1.0).abs() < 0.02
}

/// Pairs of photos with nearly the same hash, the lower number first. Those with a
/// few different bits still have a quarter with at most one, so it's enough to
/// look for that.
fn candidates(list: &[Seen]) -> Vec<(u32, u32)> {
    const PARTS: usize = 4;
    const VALUES: usize = 1 << 16;
    let part = |hash: u64, at: usize| (hash >> (16 * at)) as u16;
    let mut near: Vec<Vec<u32>> = vec![Vec::new(); list.len()];
    for at in 0..PARTS {
        // All photos in the order of that part, and where each value starts.
        let mut starts = vec![0u32; VALUES + 1];
        for seen in list {
            starts[part(seen.hash, at) as usize + 1] += 1;
        }
        for value in 0..VALUES {
            starts[value + 1] += starts[value];
        }
        let mut next = starts.clone();
        let mut order = vec![0u32; list.len()];
        for (number, seen) in (0..).zip(list) {
            let next = &mut next[part(seen.hash, at) as usize];
            order[*next as usize] = number;
            *next += 1;
        }
        near.par_iter_mut().enumerate().for_each(|(number, near)| {
            let seen = &list[number];
            let own = part(seen.hash, at);
            for value in std::iter::once(own).chain((0..16).map(|bit| own ^ 1 << bit)) {
                let same = starts[value as usize] as usize..starts[value as usize + 1] as usize;
                let same = &order[same];
                // They are in order, so those after it are at the end.
                let after = &same[same.partition_point(|other| *other as usize <= number)..];
                for &other in after {
                    if near.len() == MOST {
                        return;
                    }
                    if seen.could_be(&list[other as usize]) && !near.contains(&other) {
                        near.push(other);
                    }
                }
            }
        });
    }
    let pairs = list.iter().zip(near).flat_map(|(seen, near)| {
        let pair = |other: u32| {
            let other = list[other as usize].photo;
            (seen.photo.min(other), seen.photo.max(other))
        };
        near.into_iter().map(pair).collect::<Vec<_>>()
    });
    pairs.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(photo: u32, hash: u64) -> Seen {
        Seen {
            photo,
            hash,
            taken: (1_000_000, true),
            places: 1,
            shape: 1.5,
        }
    }

    #[test]
    fn hashes_that_nearly_match_are_found() {
        let one = 0x0123_4567_89ab_cdefu64;
        let list = [
            seen(5, one),
            // A bit in every part, and two more.
            seen(3, one ^ 0x0001_0010_0100_1003),
            seen(4, one ^ 0xff),
            seen(1, !one),
            seen(9, one),
        ];
        let mut found = candidates(&list);
        found.sort_unstable();
        assert_eq!(found, [(3, 5), (3, 9), (5, 9)]);
        // The same as looking at every pair.
        let mut state = 7u64;
        let mut random = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 20
        };
        let mut list = Vec::new();
        for photo in 0..600 {
            let near = random() % 40 * 0x9e37_79b9_7f4a_7c15;
            let flips = (0..random() % 5).fold(0, |all, _| all | 1 << (random() % 64));
            list.push(seen(photo, near ^ flips));
        }
        let mut all: Vec<(u32, u32)> = Vec::new();
        for (at, one) in list.iter().enumerate() {
            let after = list[at + 1..].iter().filter(|other| one.could_be(other));
            all.extend(after.take(MOST).map(|other| (one.photo, other.photo)));
        }
        let found: HashSet<(u32, u32)> = candidates(&list).into_iter().collect();
        let few: HashMap<u32, usize> = all.iter().fold(HashMap::new(), |mut few, pair| {
            *few.entry(pair.0).or_default() += 1;
            few
        });
        assert!(all.len() > 2000);
        for pair in all.iter().filter(|pair| few[&pair.0] < MOST) {
            assert!(found.contains(pair), "{pair:?}");
        }
    }

    #[test]
    fn only_what_can_be_the_same_is_compared() {
        let pair = |change: fn(&mut Seen)| {
            let mut other = seen(2, 77);
            change(&mut other);
            candidates(&[seen(1, 77), other]).len()
        };
        assert_eq!(pair(|_| ()), 1);
        // On another drive, in another shape, at another time.
        assert_eq!(pair(|other| other.places = 2), 0);
        assert_eq!(pair(|other| other.shape = 0.66), 0);
        assert_eq!(pair(|other| other.taken.0 += 5000), 0);
        assert_eq!(pair(|other| other.taken = (0, false)), 1);
        assert_eq!(pair(|other| other.taken.0 += 7 * 3_600_000 + 900), 1);
        assert_eq!(pair(|other| other.taken.0 += 48 * 3_600_000), 0);
        assert_eq!(pair(|other| other.shape = 0.0), 1);
    }

    #[test]
    fn a_picture_that_is_everywhere_does_not_take_forever() {
        let list: Vec<Seen> = (0..20_000).map(|photo| seen(photo, 3)).collect();
        assert!(candidates(&list).len() <= 20_000 * MOST);
    }
}
