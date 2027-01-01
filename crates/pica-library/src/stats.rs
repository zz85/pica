//! Counts and times what the app does, to see how fast it is in real use.
//!
//! Times go into buckets, four for every doubling. So a percentile is off by a
//! tenth at most, a million times take as much room as ten, and two days are put
//! together by adding up their buckets. All of it stays in the catalog.

use crate::{dates, library::Shared, log::Log};
use anyhow::Result;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

macro_rules! measures {
    ($($(#[$about:meta])* $measure:ident $name:literal,)*) => {
        /// What is timed. The names are what the catalog calls them.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Measure { $($(#[$about])* $measure,)* }

        impl Measure {
            pub fn name(self) -> &'static str {
                match self { $(Self::$measure => $name,)* }
            }

            pub fn named(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$measure),)* _ => None }
            }
        }
    };
}

measures! {
    /// From the start of the app to the first frame with photos.
    Launch "launch",
    /// How long a photo was open.
    View "view",
    /// From opening a photo until there was anything to see of it.
    Appear "appear",
    /// Until it was as sharp as the window.
    Sharp "sharp",
    /// How long it was open if it never got there.
    Unsharp "unsharp",
    /// What the app does for one frame.
    Frame "frame",
    /// From one frame to the next, while something moves.
    Gap "gap",
    /// Loading a thumbnail for the photo view.
    OpenThumb "open thumbnail",
    /// The same for an original on a drive.
    OpenDrive "open original",
    /// A picture from a service that was still in memory.
    OpenMemory "open from memory",
    /// One that was still on the disk.
    OpenDisk "open from disk",
    /// One that had to be fetched.
    OpenCloud "open from cloud",
    /// Handing pixels to the GPU.
    ToGpu "to gpu",
    /// Decoding a thumbnail for the grid.
    Preview "preview",
    /// Sorting and filtering, for another list of photos on screen.
    Rebuild "rebuild",
    /// From words to the first photos.
    Search "search",
    /// Until a service has told all it knows about them.
    SearchCloud "search cloud",
    /// Getting a small picture from a service, to make a thumbnail from.
    FetchSmall "fetch small",
    /// Getting one that's about as large as the window.
    FetchScreen "fetch screen",
    /// Getting every pixel, but not the file that was uploaded.
    FetchFull "fetch full",
    /// Trying to, for as long as that took.
    FetchFailed "fetch failed",
    /// Getting the file that was uploaded.
    Download "download",
    Upload "upload",
    /// Reading a new file on a drive.
    Read "read",
    /// Making tiles and a thumbnail.
    Sharpen "sharpen",
    /// Making them again after an edit.
    Develop "develop",
    Export "export",
}

/// Four for each doubling of the microseconds.
pub const BUCKETS: u8 = 128;

fn bucket(micros: u64) -> u8 {
    if micros < 4 {
        return micros as u8;
    }
    let doublings = micros.ilog2();
    let quarter = (micros >> (doublings - 2)) & 3;
    ((doublings as u64 - 1) * 4 + quarter).min(BUCKETS as u64 - 1) as u8
}

/// The shortest time that belongs to a bucket.
pub fn start_of(bucket: u8) -> Duration {
    let bucket = bucket as u64;
    Duration::from_micros(match bucket {
        0..4 => bucket,
        _ => (4 + bucket % 4) << (bucket / 4 - 1),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bucket {
    pub count: u64,
    /// All of them together.
    pub micros: u64,
    pub longest: u64,
    pub bytes: u64,
}

/// How often something took how long.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    pub buckets: BTreeMap<u8, Bucket>,
}

impl Timing {
    fn note(&mut self, took: Duration, bytes: u64) {
        let micros = took.as_micros() as u64;
        self.add(
            bucket(micros),
            Bucket {
                count: 1,
                micros,
                longest: micros,
                bytes,
            },
        );
    }

    pub(crate) fn add(&mut self, bucket: u8, more: Bucket) {
        let own = self.buckets.entry(bucket).or_default();
        own.count += more.count;
        own.micros += more.micros;
        own.longest = own.longest.max(more.longest);
        own.bytes += more.bytes;
    }

    pub fn merge(&mut self, other: &Self) {
        for (bucket, more) in &other.buckets {
            self.add(*bucket, *more);
        }
    }

    /// What came after `before`, which this started from.
    fn since(&self, before: Option<&Self>) -> Self {
        let mut left = self.clone();
        for (at, old) in before.iter().flat_map(|before| &before.buckets) {
            if let Some(own) = left.buckets.get_mut(at) {
                own.count -= old.count;
                own.micros -= old.micros;
                own.bytes -= old.bytes;
            }
        }
        left.buckets.retain(|_, bucket| bucket.count > 0);
        left
    }

    fn sum(&self, of: impl Fn(&Bucket) -> u64) -> u64 {
        self.buckets.values().map(of).sum()
    }

    pub fn count(&self) -> u64 {
        self.sum(|bucket| bucket.count)
    }

    pub fn bytes(&self) -> u64 {
        self.sum(|bucket| bucket.bytes)
    }

    pub fn mean(&self) -> Duration {
        Duration::from_micros(self.sum(|bucket| bucket.micros) / self.count().max(1))
    }

    pub fn longest(&self) -> Duration {
        let longest = self.buckets.values().map(|bucket| bucket.longest).max();
        Duration::from_micros(longest.unwrap_or(0))
    }

    /// The time that this part of them stayed within, such as 0.5 for the median.
    pub fn within(&self, part: f64) -> Duration {
        let mut left = (self.count() as f64 * part).ceil().max(1.0) as u64;
        for bucket in self.buckets.values() {
            if bucket.count >= left {
                return Duration::from_micros(bucket.micros / bucket.count);
            }
            left -= bucket.count;
        }
        Duration::ZERO
    }

    /// Which part of them took no longer than this, going by whole buckets.
    pub fn part_within(&self, time: Duration) -> f64 {
        let last = bucket(time.as_micros() as u64);
        let within = self.buckets.range(..=last).map(|(_, b)| b.count);
        within.sum::<u64>() as f64 / self.count().max(1) as f64
    }
}

/// All timings, by what they're of and by the service, if one has to do with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Timings(pub BTreeMap<(Measure, Cow<'static, str>), Timing>);

impl Timings {
    /// Of all services together.
    pub fn of(&self, measure: Measure) -> Timing {
        let mut all = Timing::default();
        for timing in self.services(measure).map(|(_, timing)| timing) {
            all.merge(timing);
        }
        all
    }

    /// The same for each service that has any.
    pub fn services(&self, measure: Measure) -> impl Iterator<Item = (&str, &Timing)> {
        let from = (measure, Cow::Borrowed(""));
        let same = self.0.range(from..).take_while(move |t| t.0.0 == measure);
        same.map(|((_, service), timing)| (&**service, timing))
    }

    pub fn merge(&mut self, other: &Self) {
        for (what, timing) in &other.0 {
            self.0.entry(what.clone()).or_default().merge(timing);
        }
    }

    fn since(&self, before: &Self) -> Self {
        let new = |(what, timing): (&(Measure, Cow<'static, str>), &Timing)| {
            let new = timing.since(before.0.get(what));
            (!new.buckets.is_empty()).then(|| (what.clone(), new))
        };
        Self(self.0.iter().filter_map(new).collect())
    }
}

/// Which time a [`Report`] is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Since {
    #[default]
    Launch,
    Today,
    /// The last 30 days, with today.
    Month,
    Ever,
}

/// What there is to know about how the app has been doing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub timings: Timings,
    /// Bytes that small tiles, thumbnails, large pictures from the cloud and the
    /// catalog take on the disk.
    pub tiles: u64,
    pub thumbs: u64,
    pub closeups: u64,
    pub catalog: u64,
    /// Bytes of memory that are the app's own.
    pub memory: u64,
}

/// Takes note of times, from any thread.
#[derive(Default)]
pub struct Stats {
    /// The same one by one, with a few words about each. Only the last ones.
    pub log: Log,
    /// Since the app was started. Nobody holds on to this for longer than it
    /// takes to add a number or to copy it.
    now: Mutex<Timings>,
    /// As much of that as is in the catalog.
    saved: Mutex<Timings>,
}

impl Stats {
    pub fn note(&self, measure: Measure, took: Duration) {
        self.note_from(measure, "", took, 0);
    }

    /// The same for something from a service.
    pub fn note_from(&self, measure: Measure, service: &'static str, took: Duration, bytes: usize) {
        let mut now = self.now.lock().unwrap();
        let what = (measure, Cow::Borrowed(service));
        now.0.entry(what).or_default().note(took, bytes as u64);
    }

    /// Times something, if it works.
    pub fn time<T>(&self, measure: Measure, work: impl FnOnce() -> Result<T>) -> Result<T> {
        let started = Instant::now();
        let done = work()?;
        self.note(measure, started.elapsed());
        Ok(done)
    }

    /// Everything since the app was started.
    pub fn now(&self) -> Timings {
        self.now.lock().unwrap().clone()
    }

    /// Adds what's new to the catalog.
    pub(crate) fn save(&self, shared: &Shared) -> Result<()> {
        let mut saved = self.saved.lock().unwrap();
        let now = self.now();
        let new = now.since(&saved);
        if !new.0.is_empty() {
            let mut catalog = shared.catalog.lock().unwrap();
            catalog.transaction(|catalog| catalog.add_timings(today(), &new))?;
            *saved = now;
        }
        Ok(())
    }

    /// Reads from disk.
    pub(crate) fn report(&self, shared: &Shared, since: Since) -> Result<Report> {
        let first = match since {
            Since::Launch => None,
            Since::Today => Some(today()),
            Since::Month => Some(today() - 29),
            Since::Ever => Some(i32::MIN),
        };
        let timings = match first {
            None => self.now(),
            Some(first) => {
                let saved = self.saved.lock().unwrap();
                let mut all = shared.reader.lock().unwrap().timings(first)?;
                all.merge(&self.now().since(&saved));
                all
            }
        };
        let size = |name: &str| on_disk(&shared.dir.join(name));
        Ok(Report {
            timings,
            tiles: size("tiles"),
            thumbs: size("thumbs"),
            closeups: shared.closeups.bytes(),
            catalog: size("catalog.db") + size("catalog.db-wal"),
            memory: memory(),
        })
    }
}

/// The day it is here, counted from 1970.
fn today() -> i32 {
    dates::day(dates::from_file_time(SystemTime::now()))
}

/// Files can have holes, which take no room.
fn on_disk(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    path.metadata().map_or(0, |info| info.blocks() * 512)
}

/// What Activity Monitor calls the app's memory.
fn memory() -> u64 {
    // SAFETY: it's plain numbers, and exactly what this version of the call fills.
    unsafe {
        let mut usage: libc::rusage_info_v2 = std::mem::zeroed();
        let to = (&raw mut usage).cast();
        match libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, to) {
            0 => usage.ri_phys_footprint,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(millis: impl IntoIterator<Item = u64>) -> Timing {
        let mut timing = Timing::default();
        for millis in millis {
            timing.note(Duration::from_millis(millis), 10);
        }
        timing
    }

    #[test]
    fn buckets_are_in_order_and_narrow() {
        let mut before = 0;
        for micros in (0..5000).chain((1..60).map(|n| n * 70_000_000)) {
            let own = bucket(micros);
            assert!(own >= before, "{micros}");
            let start = start_of(own).as_micros() as u64;
            assert!(start <= micros, "{micros} is before {start}");
            if own < BUCKETS - 1 {
                let end = start_of(own + 1).as_micros() as u64;
                assert!(micros < end && end - start <= start.div_ceil(4).max(1));
            }
            before = own;
        }
        assert_eq!(bucket(u64::MAX), BUCKETS - 1);
    }

    #[test]
    fn percentiles_are_close() {
        let timing = timing(1..=1000);
        assert_eq!((timing.count(), timing.bytes()), (1000, 10_000));
        for part in [0.01, 0.5, 0.95, 0.99] {
            let (is, wanted) = (timing.within(part).as_secs_f64(), part);
            assert!((is / wanted - 1.0).abs() < 0.12, "{part}: {is}");
        }
        assert_eq!(timing.longest(), Duration::from_secs(1));
        assert_eq!(timing.mean(), Duration::from_micros(500_500));
        assert!((timing.part_within(Duration::from_millis(100)) - 0.1).abs() < 0.02);
        assert_eq!(Timing::default().within(0.5), Duration::ZERO);
    }

    #[test]
    fn what_is_new_is_the_difference() {
        let (first, both) = (timing([1, 30]), timing([1, 30, 30, 900]));
        let new = both.since(Some(&first));
        assert_eq!((new.count(), new.bytes()), (2, 20));
        let mut again = first.clone();
        again.merge(&new);
        assert_eq!(again, both);
        assert_eq!(both.since(None), both);
        assert!(both.since(Some(&both)).buckets.is_empty());
    }

    #[test]
    fn services_are_told_apart() {
        let stats = Stats::default();
        let second = Duration::from_secs(1);
        stats.note(Measure::OpenCloud, second);
        stats.note_from(Measure::FetchFull, "google", second, 5);
        stats.note_from(Measure::FetchFull, "amazon", second * 3, 7);
        stats.note(Measure::Download, second);
        let now = stats.now();
        let services: Vec<&str> = now.services(Measure::FetchFull).map(|s| s.0).collect();
        assert_eq!(services, ["amazon", "google"]);
        let all = now.of(Measure::FetchFull);
        assert_eq!((all.count(), all.bytes()), (2, 12));
        assert_eq!(now.of(Measure::Export).count(), 0);
        assert!(memory() > 1 << 20);
    }
}
