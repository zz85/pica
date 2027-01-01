//! A memory-mapped file with room for the same few things about every photo.
//!
//! It grows by segments of 16K photos. Within a segment each column has its own
//! region, so that using one of them leaves the others on the disk.

use anyhow::{Context, Result, ensure};
use memmap2::{Advice, Mmap, MmapOptions};
use rayon::prelude::*;
use std::{
    fs::{File, OpenOptions},
    ops::Range,
    os::unix::fs::FileExt,
    path::Path,
    sync::{Mutex, OnceLock},
};

const HEADER: u64 = 16384;
/// Photos per segment. Every region in a segment starts on a memory page.
pub const SEGMENT: u32 = 16384;
/// Room for 67 million photos.
const SEGMENTS: usize = 4096;
const MEMORY_PAGE: usize = 16384;

pub struct Slots {
    file: File,
    segments: Box<[OnceLock<Mmap>]>,
    growing: Mutex<()>,
    /// How many bytes each photo has in each column.
    sizes: &'static [usize],
}

impl Slots {
    /// Opens a file, or starts a new one. `kind` is how it begins.
    pub fn open(path: &Path, kind: &[u8; 8], sizes: &'static [usize]) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        let length = file.metadata()?.len();
        if length == 0 {
            file.set_len(HEADER)?;
            file.write_all_at(kind, 0)?;
        } else {
            let mut found = [0; 8];
            ensure!(
                file.read_exact_at(&mut found, 0).is_ok() && &found == kind,
                "{} is something else",
                path.display()
            );
        }
        let slots = Self {
            file,
            segments: (0..SEGMENTS).map(|_| OnceLock::new()).collect(),
            growing: Mutex::new(()),
            sizes,
        };
        let whole = length.saturating_sub(HEADER) / slots.region(sizes.len()) as u64;
        for segment in 0..whole as usize {
            slots.map(segment)?;
        }
        Ok(slots)
    }

    /// Where a column starts in a segment. One past the last is the segment's size.
    fn region(&self, column: usize) -> usize {
        self.sizes[..column].iter().sum::<usize>() * SEGMENT as usize
    }

    fn map(&self, segment: usize) -> Result<()> {
        let bytes = self.region(self.sizes.len());
        // SAFETY: the file only ever grows while it is open.
        let map = unsafe {
            MmapOptions::new()
                .offset(HEADER + (segment * bytes) as u64)
                .len(bytes)
                .map(&self.file)?
        };
        let _ = self.segments[segment].set(map);
        Ok(())
    }

    /// Makes room for a segment. Space on disk is only used once it's written.
    fn grow(&self, segment: usize) -> Result<()> {
        ensure!(segment < SEGMENTS, "there's no room for more photos");
        if self.segments[segment].get().is_some() {
            return Ok(());
        }
        let _growing = self.growing.lock().unwrap();
        if self.segments[segment].get().is_some() {
            return Ok(());
        }
        let end = HEADER + (segment as u64 + 1) * self.region(self.sizes.len()) as u64;
        if self.file.metadata()?.len() < end {
            self.file.set_len(end)?;
        }
        self.map(segment)
    }

    /// A number that belongs to the whole file. 0 at first.
    pub fn note(&self) -> Result<u64> {
        let mut note = [0; 8];
        self.file.read_exact_at(&mut note, 8)?;
        Ok(u64::from_le_bytes(note))
    }

    pub fn set_note(&self, note: u64) -> Result<()> {
        Ok(self.file.write_all_at(&note.to_le_bytes(), 8)?)
    }

    /// How many photos there's room for at the moment.
    pub fn room(&self) -> u32 {
        let segments = self.segments.iter().take_while(|s| s.get().is_some());
        segments.count() as u32 * SEGMENT
    }

    /// What a photo has in a column: zeros if that was never written, or nothing if
    /// the file isn't as long.
    pub fn get(&self, column: usize, photo: u32) -> Option<&[u8]> {
        self.run(column, photo..photo + 1)
    }

    /// The same for several photos next to each other in one segment.
    pub fn run(&self, column: usize, photos: Range<u32>) -> Option<&[u8]> {
        let map = self
            .segments
            .get((photos.start / SEGMENT) as usize)?
            .get()?;
        let bytes = self.sizes[column];
        let start = self.region(column) + (photos.start % SEGMENT) as usize * bytes;
        Some(&map[start..start + photos.len() * bytes])
    }

    /// Writes one column of photos next to each other. Safe to call in parallel.
    pub fn write(&self, column: usize, first: u32, all: &[u8]) -> Result<()> {
        let bytes = self.sizes[column];
        ensure!(
            all.len().is_multiple_of(bytes),
            "that isn't for whole photos"
        );
        let (mut photo, mut rest) = (first, all);
        while !rest.is_empty() {
            let (segment, at) = ((photo / SEGMENT) as usize, (photo % SEGMENT) as usize);
            self.grow(segment)?;
            let run = (rest.len() / bytes).min(SEGMENT as usize - at);
            let (now, later) = rest.split_at(run * bytes);
            let start = segment * self.region(self.sizes.len()) + self.region(column) + at * bytes;
            self.file.write_all_at(now, HEADER + start as u64)?;
            (photo, rest) = (photo + run as u32, later);
        }
        Ok(())
    }

    /// Leaves written data out of the file cache, so benchmarks read from disk.
    #[cfg(target_os = "macos")]
    pub fn bypass_cache(&self) {
        use std::os::fd::AsRawFd;
        // SAFETY: the descriptor is open for as long as `self` is.
        unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_NOCACHE, 1) };
    }

    /// Reads a column of these photos into memory, so that using it later doesn't
    /// wait for the disk.
    pub fn load(&self, column: usize, photos: &[u32]) {
        const CHUNK: usize = 2048;
        // What's this close together is read as one piece.
        let gap = (4 * MEMORY_PAGE / self.sizes[column]) as u32;
        photos.par_chunks(CHUNK).for_each(|chunk| {
            let mut chunk = chunk.to_vec();
            chunk.sort_unstable();
            for run in chunk.chunk_by(|a, b| b - a <= gap && a / SEGMENT == b / SEGMENT) {
                self.load_run(column, run[0]..run[run.len() - 1] + 1);
            }
        });
    }

    /// Reads a column of every photo into memory.
    pub fn load_all(&self, column: usize) {
        const CHUNK: u32 = 4096;
        (0..self.room() / CHUNK)
            .into_par_iter()
            .for_each(|chunk| self.load_run(column, chunk * CHUNK..(chunk + 1) * CHUNK));
    }

    /// Photos in a run are in the same segment.
    fn load_run(&self, column: usize, run: Range<u32>) {
        let segment = self.segments.get((run.start / SEGMENT) as usize);
        let Some(map) = segment.and_then(OnceLock::get) else {
            return;
        };
        let size = self.sizes[column];
        let start = self.region(column) + (run.start % SEGMENT) as usize * size;
        let bytes = &map[start..start + run.len() * size];
        let _ = map.advise_range(Advice::WillNeed, start, bytes.len());
        for page in bytes.chunks(MEMORY_PAGE) {
            // The run may start in the middle of a page, so touch both ends.
            std::hint::black_box((page[0], page[page.len() - 1]));
        }
    }
}
