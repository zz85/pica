//! 512 px JPEG thumbnails, one after another in a single file.
//!
//! The file is only ever added to. The catalog records where each photo's
//! thumbnail is, so bytes left behind by a crash are wasted but harmless.
//! Pixels are Display P3.

use anyhow::{Context, Result, ensure};
use std::{
    fs::{File, OpenOptions},
    os::{fd::AsRawFd, unix::fs::FileExt},
    path::Path,
    sync::{Mutex, RwLock},
};

/// Where a thumbnail is: 40 bits of offset, then 24 bits of length. Never zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place(u64);

impl Place {
    fn new(offset: u64, length: usize) -> Result<Self> {
        ensure!(offset < 1 << 40, "the thumbnail file is full");
        ensure!(length > 0 && length < 1 << 24, "bad thumbnail size");
        Ok(Self(offset << 24 | length as u64))
    }

    pub fn from_number(number: i64) -> Option<Self> {
        (number != 0).then_some(Self(number as u64))
    }

    pub fn number(self) -> i64 {
        self.0 as i64
    }
}

pub struct Thumbs {
    file: File,
    end: Mutex<u64>,
    /// Indexed by photo, zero when there is none. Never locked during a read
    /// or write of the file.
    places: RwLock<Vec<u64>>,
}

impl Thumbs {
    pub fn open(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        let end = Mutex::new(file.metadata()?.len());
        Ok(Self {
            file,
            end,
            places: RwLock::default(),
        })
    }

    pub fn has(&self, photo: u32) -> bool {
        self.place(photo).is_some()
    }

    fn place(&self, photo: u32) -> Option<Place> {
        let places = self.places.read().unwrap();
        places
            .get(photo as usize)
            .and_then(|&n| Place::from_number(n as i64))
    }

    /// Records where a photo's thumbnail is, or that it has none.
    pub fn set(&self, photo: u32, place: Option<Place>) {
        let mut places = self.places.write().unwrap();
        if places.len() <= photo as usize {
            places.resize(photo as usize + 1, 0);
        }
        places[photo as usize] = place.map_or(0, |p| p.0);
    }

    pub fn set_all(&self, places: Vec<u64>) {
        *self.places.write().unwrap() = places;
    }

    pub fn count_missing(&self, photos: &[u32]) -> u32 {
        let places = self.places.read().unwrap();
        let missing = |photo: &&u32| places.get(**photo as usize).is_none_or(|&n| n == 0);
        photos.iter().filter(missing).count() as u32
    }

    pub fn append(&self, jpeg: &[u8]) -> Result<Place> {
        let mut end = self.end.lock().unwrap();
        let place = Place::new(*end, jpeg.len())?;
        self.file.write_all_at(jpeg, *end)?;
        *end += jpeg.len() as u64;
        Ok(place)
    }

    /// Gives a thumbnail's space back to the disk.
    pub fn free(&self, place: Place) {
        const BLOCK: u64 = 4096;
        let (offset, length) = (place.0 >> 24, place.0 & 0xff_ffff);
        let start = offset.next_multiple_of(BLOCK);
        let end = (offset + length) / BLOCK * BLOCK;
        if start < end {
            let hole = libc::fpunchhole_t {
                fp_flags: 0,
                reserved: 0,
                fp_offset: start as i64,
                fp_length: (end - start) as i64,
            };
            // Not every drive can do this. Then the space is wasted, but no more.
            // SAFETY: the descriptor is open, and `hole` outlives the call.
            unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_PUNCHHOLE, &hole) };
        }
    }

    /// Reads a thumbnail from disk.
    pub fn read(&self, photo: u32) -> Result<Vec<u8>> {
        self.read_at(self.place(photo).context("no thumbnail yet")?)
    }

    /// Reads what's at a place, whichever photo it belongs to.
    pub fn read_at(&self, place: Place) -> Result<Vec<u8>> {
        let mut jpeg = vec![0; (place.0 & 0xff_ffff) as usize];
        self.file.read_exact_at(&mut jpeg, place.0 >> 24)?;
        Ok(jpeg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_survive_reopening() {
        let path = std::env::temp_dir().join(format!("pica-thumbs-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let thumbs = Thumbs::open(&path).unwrap();
        let first = thumbs.append(b"first").unwrap();
        let second = thumbs.append(b"the second").unwrap();
        thumbs.set(7, Some(second));
        thumbs.set(2, Some(first));
        assert_eq!(thumbs.read(2).unwrap(), b"first");
        assert_eq!(thumbs.read(7).unwrap(), b"the second");
        assert!(!thumbs.has(3) && !thumbs.has(99) && thumbs.read(3).is_err());
        assert!(thumbs.append(b"").is_err());

        let again = Thumbs::open(&path).unwrap();
        let third = again.append(b"third").unwrap();
        again.set(0, Some(third));
        again.set(7, Place::from_number(second.number()));
        assert_eq!(again.read(0).unwrap(), b"third");
        assert_eq!(again.read(7).unwrap(), b"the second");
        again.set(7, None);
        assert!(!again.has(7));

        // Freeing one leaves its neighbors alone, and the disk gets it back.
        use std::os::unix::fs::MetadataExt;
        let blocks = || std::fs::metadata(&path).unwrap().blocks() * 512;
        let large = again.append(&[7; 100_000]).unwrap();
        let next = again.append(b"next").unwrap();
        again.file.sync_all().unwrap();
        let before = blocks();
        again.free(large);
        again.file.sync_all().unwrap();
        assert!(blocks() + 80_000 <= before, "{} of {before}", blocks());
        again.set(1, Some(next));
        assert_eq!(again.read(1).unwrap(), b"next");
        assert_eq!(again.read(0).unwrap(), b"third");
        std::fs::remove_file(path).unwrap();
    }
}
