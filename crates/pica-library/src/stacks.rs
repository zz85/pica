//! Finds shots of the same thing, so that the grid can show one for all of them.
//!
//! Only photos taken right after each other are compared, by [`Sketch`]. How
//! much two look alike is saved, so each pair is compared once. The user says how
//! long taking all of a stack may have lasted, which only cuts it differently.

use crate::{
    edits,
    library::Shared,
    priority,
    similar::{ALIKE, MISSES, PAUSE, Sketch},
};
use anyhow::Result;
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Condvar, Mutex, RwLock},
    time::{Duration, Instant},
};

/// Photos to go through before saving what was found.
const BATCH: usize = 256;
/// Photos come in one after another, so this waits for some more.
const PATIENCE: Duration = Duration::from_millis(400);
/// Stacks appear this often while there are many photos to go through.
const NEWS: Duration = Duration::from_secs(2);
const THREADS: usize = 3;
/// How long taking all of a stack can have lasted if the user hasn't said.
const USUAL: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct Stacks {
    state: Mutex<State>,
    ready: Condvar,
    /// The stack of each photo, by its number.
    of: RwLock<Arc<Vec<Option<u32>>>>,
}

#[derive(Default)]
struct State {
    /// The grid folds stacks.
    on: bool,
    /// Someone else wants to know about them.
    wanted: bool,
    /// The most milliseconds between the first and last shot of a stack.
    most: i64,
    /// There may be photos that weren't compared yet.
    needed: bool,
    /// Photos are being compared.
    busy: bool,
    /// The user is waiting for it.
    urgent: bool,
    /// What the photos before and after each other have in common, in percent.
    likeness: HashMap<(u32, u32), u8>,
}

impl State {
    fn is_on(&self) -> bool {
        self.on || self.wanted
    }
}

impl Stacks {
    pub fn load(&self, all: Vec<(u32, u32, u8)>) {
        let all = all.into_iter().map(|(a, b, percent)| ((a, b), percent));
        self.state.lock().unwrap().likeness = all.collect();
    }

    /// Looks for stacks from now on that took no longer than this, or stops.
    pub fn turn(&self, on: Option<Duration>) {
        let mut state = self.state.lock().unwrap();
        state.on = on.is_some();
        if let Some(most) = on {
            state.most = most.as_millis() as i64;
            (state.needed, state.urgent) = (true, true);
        }
        self.ready.notify_all();
    }

    /// Looks for stacks from now on, even if the grid doesn't fold them.
    pub fn start(&self) {
        let mut state = self.state.lock().unwrap();
        if !state.on && !state.wanted {
            state.most = USUAL.as_millis() as i64;
            (state.needed, state.urgent) = (true, true);
        }
        state.wanted = true;
        self.ready.notify_all();
    }

    /// Whether more may be found soon.
    pub fn is_busy(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.is_on() && (state.needed || state.busy)
    }

    /// Photos have come, gone or changed.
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
        let mut state = self.state.lock().unwrap();
        let known = |pair: &(u32, u32)| !gone.contains(&pair.0) && !gone.contains(&pair.1);
        state.likeness.retain(|pair, _| known(pair));
        state.needed = true;
        self.ready.notify_all();
    }

    /// The stack of each photo, by its number. Shorter if the last have none.
    pub fn all(&self) -> Arc<Vec<Option<u32>>> {
        self.of.read().unwrap().clone()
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

    /// Joins what looks alike, given when each photo was taken. Returns whether
    /// anything is different now.
    fn regroup(&self, pairs: &[(u32, u32)], taken: &[i64]) -> bool {
        let (alike, most) = {
            let state = self.state.lock().unwrap();
            let alike = |pair: &&(u32, u32)| {
                let percent = state.likeness.get(pair).copied().unwrap_or(0);
                percent as f32 >= ALIKE * 100.0
            };
            let alike: Vec<(u32, u32)> = pairs.iter().filter(alike).copied().collect();
            (alike, state.most)
        };
        let found = join(&alike, taken, most);
        let mut of = self.of.write().unwrap();
        let changed = **of != found;
        if changed {
            *of = Arc::new(found);
        }
        changed
    }
}

/// Gives photos that are connected the same number, if taking them lasted no
/// longer than `most`.
fn join(pairs: &[(u32, u32)], taken: &[i64], most: i64) -> Vec<Option<u32>> {
    let mut parents: HashMap<u32, u32> = HashMap::new();
    fn root(parents: &mut HashMap<u32, u32>, photo: u32) -> u32 {
        let mut at = photo;
        while let Some(&next) = parents.get(&at).filter(|next| **next != at) {
            at = next;
        }
        parents.insert(photo, at);
        at
    }
    for &(a, b) in pairs {
        let (a, b) = (root(&mut parents, a), root(&mut parents, b));
        parents.insert(a.max(b), a.min(b));
        parents.insert(a.min(b), a.min(b));
    }
    let mut runs: HashMap<u32, Vec<(i64, u32)>> = HashMap::new();
    for photo in parents.keys().copied().collect::<Vec<_>>() {
        if let Some(&taken) = taken.get(photo as usize) {
            let run = runs.entry(root(&mut parents, photo)).or_default();
            run.push((taken, photo));
        }
    }
    let mut stacks = vec![None; taken.len()];
    for run in runs.values_mut() {
        run.sort_unstable();
        for stack in cut(run, most).into_iter().filter(|stack| stack.len() > 1) {
            let number = stack.iter().map(|shot| shot.1).min();
            for (_, photo) in stack {
                stacks[*photo as usize] = number;
            }
        }
    }
    stacks
}

/// Cuts a run of shots, oldest first, until no part lasted longer than `most`.
/// That's always at the longest pause, so that a burst stays in one piece. If
/// several are as long, at the one closest to the middle.
fn cut(run: &[(i64, u32)], most: i64) -> Vec<&[(i64, u32)]> {
    let (mut parts, mut todo) = (Vec::new(), vec![run]);
    while let Some(run) = todo.pop() {
        let (first, last) = (run[0].0, run[run.len() - 1].0);
        if last - first <= most {
            parts.push(run);
            continue;
        }
        let pause = |at: &usize| {
            let (before, after) = (run[at - 1].0, run[*at].0);
            (after - before, -(before + after - first - last).abs())
        };
        let at = (1..run.len()).max_by_key(pause).expect("time has passed");
        todo.extend([&run[..at], &run[at..]]);
    }
    parts
}

/// Which photos to compare, given when each was taken, newest first.
fn pairs(list: &[(i64, u32)]) -> Vec<(u32, u32)> {
    let mut pairs = Vec::new();
    for (i, &(taken, photo)) in list.iter().enumerate() {
        for &(before, other) in list[i + 1..].iter().take(1 + MISSES) {
            if taken - before > PAUSE {
                break;
            }
            pairs.push((photo, other));
        }
    }
    pairs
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
    while shared.stacks.wait(shared) {
        if let Err(error) = compare(shared, &threads) {
            shared.report(&error.context("Similar shots can't be found"));
        }
        let mut state = shared.stacks.state.lock().unwrap();
        state.busy = false;
        let wanted = state.wanted;
        drop(state);
        if wanted {
            (shared.changed)();
        }
    }
}

fn compare(shared: &Shared, threads: &rayon::ThreadPool) -> Result<()> {
    let stacks = &shared.stacks;
    let (taken, videos) = {
        let columns = shared.columns.read().unwrap();
        (columns.taken.clone(), columns.videos.clone())
    };
    let mut list: Vec<(i64, u32)> = taken.iter().copied().zip(0..).collect();
    // Without a thumbnail, there's nothing to compare yet. That also goes for
    // numbers no photo has now. And a video isn't another shot of a photo.
    list.retain(|(_, photo)| shared.thumbs.has(*photo) && !videos.contains_key(photo));
    list.par_sort_unstable_by(|a, b| b.cmp(a));
    let pairs = pairs(&list);
    let new: Vec<(u32, u32)> = {
        let state = stacks.state.lock().unwrap();
        let new = |pair: &&(u32, u32)| !state.likeness.contains_key(pair);
        pairs.iter().filter(new).copied().collect()
    };
    if stacks.regroup(&pairs, &taken) {
        shared.rebuild_view();
    }
    let mut told = Instant::now();
    let mut sketches: HashMap<u32, Option<Sketch>> = HashMap::new();
    for batch in new.chunks(BATCH) {
        if shared.closing() || !stacks.state.lock().unwrap().is_on() {
            return Ok(());
        }
        let wanted: HashSet<u32> = batch.iter().flat_map(|(a, b)| [*a, *b]).collect();
        sketches.retain(|photo, _| wanted.contains(photo));
        let missing: Vec<u32> = wanted
            .into_iter()
            .filter(|photo| !sketches.contains_key(photo))
            .collect();
        let sketch = |&photo: &u32| {
            let small = edits::small(shared, photo).ok();
            (photo, small.map(|small| Sketch::new(&small)))
        };
        let found: Vec<(u32, u32, Option<u8>)> = threads.install(|| {
            sketches.par_extend(missing.par_iter().map(sketch));
            let compare = |&(a, b): &(u32, u32)| {
                let both = sketches[&a].as_ref().zip(sketches[&b].as_ref());
                let percent = both.map(|(a, b)| (a.likeness(b) * 100.0).clamp(0.0, 100.0) as u8);
                (a, b, percent)
            };
            batch.par_iter().map(compare).collect()
        });
        shared.catalog.lock().unwrap().transaction(|catalog| {
            for (photo, other, percent) in &found {
                // What can't be read now may be readable next time.
                if let Some(percent) = percent {
                    catalog.set_likeness(*photo, *other, *percent)?;
                }
            }
            Ok(())
        })?;
        let mut state = stacks.state.lock().unwrap();
        let found = found.into_iter();
        state
            .likeness
            .extend(found.map(|(a, b, percent)| ((a, b), percent.unwrap_or(0))));
        drop(state);
        if told.elapsed() > NEWS && stacks.regroup(&pairs, &taken) {
            shared.rebuild_view();
            told = Instant::now();
        }
    }
    if stacks.regroup(&pairs, &taken) {
        shared.rebuild_view();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shots_right_after_each_other_are_compared() {
        let list = [
            (100_000, 5),
            (99_000, 1),
            (98_000, 2),
            (97_000, 3),
            (96_000, 4),
        ];
        let found = pairs(&list);
        assert_eq!(found[..3], [(5, 1), (5, 2), (5, 3)]);
        assert_eq!(found.len(), 3 + 3 + 2 + 1);
        assert!(pairs(&[(200_000, 1), (100_000, 2)]).is_empty());
    }

    #[test]
    fn what_is_connected_is_one_stack() {
        let stacks = join(&[(7, 3), (3, 9), (1, 2), (9, 8)], &[0; 12], 0);
        let of = |photo: usize| stacks[photo];
        assert!(of(7).is_some() && [3, 9, 8].iter().all(|p| of(*p) == of(7)));
        assert!(of(1) == of(2) && of(1) != of(7));
        assert_eq!((of(0), of(11), stacks.len()), (None, None, 12));
    }

    #[test]
    fn a_long_stack_is_cut_at_its_pauses() {
        // Two bursts, one shot in between, and one that nothing looks like.
        let taken = [0, 4_000, 4_500, 5_000, 30_000, 60_000, 60_500, 61_000];
        let pairs = [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5), (5, 6)];
        let within = |seconds: i64| join(&pairs, &taken, seconds * 1000);
        let (one, two) = (Some(1), Some(5));
        assert_eq!(within(120)[..7], [Some(0); 7]);
        assert_eq!(within(120)[7], None);
        // The longest pause is after the one in between.
        let first = [Some(0); 5];
        assert_eq!(within(30), [&first[..], &[two, two, None]].concat());
        // The first shot of a burst doesn't take half of it along.
        let bursts = [None, one, one, one, None, two, two, None];
        assert_eq!(within(1), bursts);
        // When none is longer than the others, both halves are as long.
        let steady: Vec<(i64, u32)> = (0..8).map(|i| (i * 1000, i as u32)).collect();
        let lengths: Vec<usize> = cut(&steady, 4000).iter().map(|part| part.len()).collect();
        assert_eq!(lengths, [4, 4]);
    }
}
