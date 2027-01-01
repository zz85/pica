//! Reads tiles into memory ahead of drawing, so the UI thread never waits for
//! the disk.

use pica_library::{
    priority,
    tiles::{TileStore, tile_bytes},
};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::{
    ops::Range,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

pub struct TileLoader {
    shared: Arc<(Mutex<State>, Condvar)>,
    base_ready: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    photos: Arc<[u32]>,
    level: usize,
    /// Positions in `photos`, as is `ready`.
    want: Range<u32>,
    ready: Range<u32>,
    closed: bool,
}

impl TileLoader {
    pub fn new(store: Arc<TileStore>) -> Self {
        let shared: Arc<(Mutex<State>, Condvar)> = Default::default();
        let base_ready = Arc::new(AtomicBool::new(false));
        let (state, base) = (shared.clone(), base_ready.clone());
        let start = |name: &str, work: Box<dyn FnOnce() + Send>| {
            thread::Builder::new()
                .name(name.into())
                .spawn(work)
                .expect("starting a tile loader");
        };
        let pool = Arc::new(
            ThreadPoolBuilder::new()
                .num_threads(6)
                .start_handler(|_| priority::loading())
                .build()
                .expect("starting tile threads"),
        );
        let (all, same_pool) = (store.clone(), pool.clone());
        start(
            "smallest tiles",
            Box::new(move || {
                same_pool.install(|| all.load_level(0));
                base.store(true, Ordering::Release);
            }),
        );
        start("tiles", Box::new(move || run(&store, &pool, &state)));
        Self { shared, base_ready }
    }

    /// Whether the smallest tiles, which stay in memory, have been read.
    pub fn base_ready(&self) -> bool {
        self.base_ready.load(Ordering::Acquire)
    }

    /// Switches to another list of photos. The positions in `kept` hold the same
    /// photos as before, when they were `moved` lower.
    pub fn show(&self, photos: Arc<[u32]>, kept: Range<u32>, moved: i64) {
        let mut state = self.shared.0.lock().unwrap();
        let before = |position: u32| position as i64 - moved;
        let start = (state.ready.start as i64).max(before(kept.start));
        let end = (state.ready.end as i64).min(before(kept.end)).max(start);
        state.ready = if start < end {
            (start + moved) as u32..(end + moved) as u32
        } else {
            0..0
        };
        state.want = 0..0;
        state.photos = photos;
    }

    /// Asks for tiles and returns the part of `want` that is in memory now.
    pub fn request(&self, level: usize, want: Range<u32>) -> Range<u32> {
        let (state, changed) = &*self.shared;
        let mut state = state.lock().unwrap();
        if state.level != level {
            state.level = level;
            state.ready = 0..0;
        }
        // One more screen each way, so steady scrolling never catches up.
        let screen = want.len() as u32;
        let count = state.photos.len() as u32;
        let ahead = want.start.saturating_sub(screen)..want.end.saturating_add(screen).min(count);
        if state.want != ahead {
            state.want = ahead;
            changed.notify_one();
        }
        let start = want.start.max(state.ready.start);
        start..want.end.min(state.ready.end).max(start)
    }
}

impl Drop for TileLoader {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().closed = true;
        self.shared.1.notify_one();
    }
}

/// The next runs to load on either side of what is ready, middle first.
fn next_runs(want: &Range<u32>, ready: &mut Range<u32>, step: u32) -> [Range<u32>; 2] {
    if ready.end < want.start || ready.start > want.end || ready.start == ready.end {
        let middle = want.start + (want.end - want.start) / 2;
        *ready = middle..middle;
    }
    // Memory loaded long ago may have been given up, so stop trusting it.
    let far = (want.end - want.start).saturating_mul(4);
    ready.start = ready.start.max(want.start.saturating_sub(far));
    ready.end = ready.end.min(want.end.saturating_add(far));
    let before = want
        .start
        .max(ready.start.saturating_sub(step))
        .min(ready.start)..ready.start;
    let after = ready.end..want.end.min(ready.end.saturating_add(step)).max(ready.end);
    [before, after]
}

/// Never runs in the pool itself, whose threads take on each other's work while
/// they wait. One that took on this loop would never get back to its own.
fn run(store: &TileStore, pool: &ThreadPool, (state, changed): &(Mutex<State>, Condvar)) {
    let mut guard = state.lock().unwrap();
    loop {
        if guard.closed {
            return;
        }
        let (level, want, photos) = (guard.level, guard.want.clone(), guard.photos.clone());
        let step = (1 << 21) / tile_bytes(level) as u32;
        let [before, after] = next_runs(&want, &mut guard.ready, step);
        if before.is_empty() && after.is_empty() {
            guard = changed.wait(guard).unwrap();
            continue;
        }
        drop(guard);
        pool.install(|| {
            for run in [&before, &after] {
                store.load(level, &photos[run.start as usize..run.end as usize]);
            }
        });
        guard = state.lock().unwrap();
        let same = guard.level == level && Arc::ptr_eq(&guard.photos, &photos);
        if same && guard.ready == (before.end..after.start) {
            guard.ready = before.start..after.end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_covers_the_request_from_the_middle() {
        let want = 1000..5000;
        let mut ready = 0..0;
        let mut rounds = 0;
        loop {
            let [before, after] = next_runs(&want, &mut ready, 300);
            assert_eq!((before.end, after.start), (ready.start, ready.end));
            if before.is_empty() && after.is_empty() {
                break;
            }
            ready = before.start..after.end;
            assert!(ready.contains(&3000));
            rounds += 1;
        }
        assert_eq!((ready.clone(), rounds), (want, 7));
        // Moving on keeps what overlaps and forgets what is far away.
        let [before, after] = next_runs(&(4900..5100), &mut ready, 300);
        assert_eq!((before.len(), after, ready.start), (0, 5000..5100, 4100));
    }

    #[test]
    fn a_changed_list_keeps_what_is_still_loaded() {
        let path = std::env::temp_dir().join(format!("pica-loader-{}", std::process::id()));
        let loader = TileLoader::new(Arc::new(TileStore::open(&path).unwrap()));
        std::fs::remove_file(path).unwrap();
        let list = |range: Range<u32>| range.collect::<Arc<[u32]>>();
        let ready = |want: Range<u32>| {
            for _ in 0..2000 {
                if loader.request(2, want.clone()) == want {
                    return true;
                }
                thread::sleep(std::time::Duration::from_millis(1));
            }
            false
        };
        loader.show(list(0..10_000), 0..0, 0);
        assert!(ready(4000..5000));
        // 50 photos added in front, and one in the middle of what's loaded.
        loader.show(list(0..10_051), 0..4550, 50);
        assert_eq!(loader.request(2, 4100..4600), 4100..4550);
        assert!(ready(4100..4600));
        loader.show(list(0..10), 0..0, 0);
        assert!(loader.request(2, 0..10).len() <= 10 && ready(0..10));
    }
}
