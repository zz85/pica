//! Large pictures of photos in the cloud, kept on the disk after somebody has looked
//! at them. Each is a file, so any of them can go at any time.

use crate::{catalog::Stamp, sharpen::File, sharpen::SPARE};
use anyhow::{Context, Result};
use objc2_foundation::{NSNumber, NSString, NSURL, NSURLIsExcludedFromBackupKey};
use pica_cloud::Size;
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

/// Bytes it may take. That's between one and three thousand photos as large as the
/// window.
const MOST: u64 = 2 << 30;
/// How files begin that aren't complete.
const UNFINISHED: &str = "unfinished";

pub struct Cache {
    dir: PathBuf,
    most: u64,
    /// None until somebody needs to know.
    kept: Mutex<Option<Kept>>,
}

#[derive(Default)]
struct Kept {
    /// By the volume, and what the service calls the file there.
    of: HashMap<(i64, u64), Vec<Entry>>,
    bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry {
    key: (i64, u64),
    /// Changes with the photo.
    stamp: u64,
    /// The longest side that was asked for. None if it's every pixel.
    longest: Option<u32>,
    bytes: u64,
    used: SystemTime,
}

fn number(bytes: &[&[u8]]) -> u64 {
    let mut hasher = blake3::Hasher::new();
    bytes.iter().for_each(|bytes| _ = hasher.update(bytes));
    let hash = hasher.finalize();
    u64::from_le_bytes(*hash.as_bytes().first_chunk().expect("a hash is longer"))
}

fn key(volume: i64, node: &str) -> (i64, u64) {
    (volume, number(&[node.as_bytes()]))
}

fn number_of(stamp: Stamp) -> u64 {
    number(&[&stamp.size.to_le_bytes(), &stamp.modified.to_le_bytes()])
}

impl Entry {
    /// Doesn't look like a picture, because it's nobody's business.
    fn name(&self) -> String {
        let ((volume, node), stamp) = (self.key, self.stamp);
        let longest = self.longest.unwrap_or(0);
        format!("{volume}-{node:016x}-{stamp:016x}-{longest}")
    }

    fn parse(name: &str, bytes: u64, used: SystemTime) -> Option<Self> {
        let mut parts = name.split('-');
        let mut next = || parts.next();
        let entry = Self {
            key: (
                next()?.parse().ok()?,
                u64::from_str_radix(next()?, 16).ok()?,
            ),
            stamp: u64::from_str_radix(next()?, 16).ok()?,
            longest: Some(next()?.parse().ok()?).filter(|longest| *longest > 0),
            bytes,
            used,
        };
        (entry.name() == name).then_some(entry)
    }

    fn rank(&self) -> u32 {
        self.longest.unwrap_or(u32::MAX)
    }
}

impl Kept {
    fn read(dir: &Path) -> Self {
        let mut kept = Self::default();
        // There's no folder before there's something in it.
        for file in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(UNFINISHED) {
                let _ = fs::remove_file(file.path());
                continue;
            }
            let about = file
                .metadata()
                .and_then(|about| Ok((about.len(), about.modified()?)));
            let entry = about
                .ok()
                .and_then(|(bytes, used)| Entry::parse(name, bytes, used));
            entry.into_iter().for_each(|entry| kept.add(entry));
        }
        kept
    }

    fn add(&mut self, entry: Entry) {
        self.remove(&entry);
        self.bytes += entry.bytes;
        self.of.entry(entry.key).or_default().push(entry);
    }

    fn remove(&mut self, entry: &Entry) {
        let Some(all) = self.of.get_mut(&entry.key) else {
            return;
        };
        let is_it = |one: &Entry| (one.stamp, one.longest) == (entry.stamp, entry.longest);
        if let Some(at) = all.iter().position(is_it) {
            self.bytes -= all.swap_remove(at).bytes;
        }
        if all.is_empty() {
            self.of.remove(&entry.key);
        }
    }

    /// Makes room by letting go of what nobody has looked at for the longest time.
    fn shrink(&mut self, to: u64) -> Vec<Entry> {
        let mut gone = Vec::new();
        if self.bytes <= to {
            return gone;
        }
        let mut all: Vec<Entry> = self.of.values().flatten().copied().collect();
        all.sort_unstable_by_key(|entry| entry.used);
        for entry in all {
            if self.bytes <= to {
                break;
            }
            self.remove(&entry);
            gone.push(entry);
        }
        gone
    }
}

impl Cache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            most: MOST,
            kept: Mutex::default(),
        }
    }

    /// Nobody holds on to it while a file is read or written.
    fn kept(&self) -> MutexGuard<'_, Option<Kept>> {
        let mut kept = self.kept.lock().unwrap();
        if kept.is_none() {
            *kept = Some(Kept::read(&self.dir));
        }
        kept
    }

    fn change<T>(&self, how: impl FnOnce(&mut Kept) -> T) -> T {
        how(self.kept().get_or_insert_default())
    }

    fn delete(&self, entries: &[Entry]) {
        for entry in entries {
            // If that doesn't work, it's found again next time.
            let _ = fs::remove_file(self.dir.join(entry.name()));
        }
    }

    /// The smallest picture that has as many pixels as that. One that isn't the photo
    /// as it is now doesn't count.
    pub fn find(&self, (volume, node, stamp): &File, size: Size) -> Option<Vec<u8>> {
        let least = match size {
            Size::Small => return None,
            Size::Screen(longest) => longest,
            Size::Full(_) => u32::MAX,
        };
        self.take(key(*volume, node), number_of(*stamp), |all| {
            let fits = all.iter().filter(|entry| entry.rank() >= least);
            fits.min_by_key(|entry| entry.rank()).copied()
        })
    }

    /// The largest one there is, for want of a better.
    pub fn best(&self, (volume, node, stamp): &File) -> Option<Vec<u8>> {
        self.take(key(*volume, node), number_of(*stamp), |all| {
            all.iter().max_by_key(|entry| entry.rank()).copied()
        })
    }

    fn take(
        &self,
        key: (i64, u64),
        stamp: u64,
        choose: impl FnOnce(&[Entry]) -> Option<Entry>,
    ) -> Option<Vec<u8>> {
        let now = SystemTime::now();
        let entry = self.change(|kept| {
            let all = kept.of.get(&key)?.iter().copied();
            let all: Vec<Entry> = all.filter(|entry| entry.stamp == stamp).collect();
            let entry = Entry {
                used: now,
                ..choose(&all)?
            };
            kept.add(entry);
            Some(entry)
        })?;
        let path = self.dir.join(entry.name());
        let picture = fs::read(&path).ok();
        match &picture {
            // It says when it was used last, also after Pica was closed.
            Some(_) => _ = fs::File::open(&path).and_then(|file| file.set_modified(now)),
            None => self.change(|kept| kept.remove(&entry)),
        }
        picture
    }

    /// Keeps a picture if there's enough room on the disk, of which so many bytes are
    /// free.
    pub fn keep(&self, file: &File, size: Size, picture: &[u8], free: u64) -> Result<()> {
        let (volume, node, stamp) = file;
        let entry = Entry {
            key: key(*volume, node),
            stamp: number_of(*stamp),
            longest: match size {
                Size::Small => return Ok(()),
                Size::Screen(longest) => Some(longest),
                Size::Full(_) => None,
            },
            bytes: picture.len() as u64,
            used: SystemTime::now(),
        };
        let (gone, fits) = self.change(|kept| {
            // It takes the place of the same one from before.
            kept.remove(&entry);
            let most = (kept.bytes + free).saturating_sub(SPARE).min(self.most);
            let left = most.checked_sub(entry.bytes);
            (kept.shrink(left.unwrap_or(most)), left.is_some())
        });
        self.delete(&gone);
        if !fits {
            self.delete(&[entry]);
            return Ok(());
        }
        if !self.dir.exists() {
            fs::create_dir_all(&self.dir)?;
            keep_out_of_backups(&self.dir);
        }
        // Whoever looks for it finds all of it or nothing.
        let mut new = tempfile::Builder::new()
            .prefix(UNFINISHED)
            .tempfile_in(&self.dir)?;
        new.write_all(picture)?;
        new.persist(self.dir.join(entry.name()))
            .context("keeping a picture")?;
        self.change(|kept| kept.add(entry));
        Ok(())
    }

    /// Deletes every picture of something in the cloud.
    pub fn forget(&self, volume: i64, node: &str) {
        let gone = self.change(|kept| {
            let gone = kept.of.remove(&key(volume, node)).unwrap_or_default();
            kept.bytes -= gone.iter().map(|entry| entry.bytes).sum::<u64>();
            gone
        });
        self.delete(&gone);
    }

    /// Deletes all pictures from a cloud library.
    pub fn forget_all(&self, volume: i64) {
        let gone = self.change(|kept| {
            let all = kept.of.values().flatten();
            let gone: Vec<Entry> = all.filter(|one| one.key.0 == volume).copied().collect();
            gone.iter().for_each(|entry| kept.remove(entry));
            gone
        });
        self.delete(&gone);
    }

    /// How much all of it takes on the disk.
    pub fn bytes(&self) -> u64 {
        self.change(|kept| kept.bytes)
    }
}

/// Everything in there can be fetched again.
pub fn keep_out_of_backups(dir: &Path) {
    let Some(path) = dir.to_str() else { return };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let yes = NSNumber::new_bool(true);
    // Not every drive can note that, and then it's only a larger backup.
    // SAFETY: this key wants a number that's true or false.
    let _ = unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PLENTY: u64 = 1 << 40;

    fn file(volume: i64, node: &str, modified: i64) -> File {
        (volume, node.into(), Stamp { size: 1, modified })
    }

    fn cache(dir: &Path) -> Cache {
        Cache {
            most: 1000,
            ..Cache::new(dir.join("closeups"))
        }
    }

    fn files(cache: &Cache) -> usize {
        fs::read_dir(&cache.dir).map_or(0, Iterator::count)
    }

    #[test]
    fn pictures_are_found_if_they_are_large_enough_and_still_right() {
        let temp = tempfile::tempdir().unwrap();
        let first = cache(temp.path());
        let one = file(1, "one", 5);
        assert!(first.find(&one, Size::Screen(100)).is_none() && first.bytes() == 0);
        first
            .keep(&one, Size::Screen(100), b"screen", PLENTY)
            .unwrap();
        first
            .keep(&one, Size::Full(400), b"every pixel", PLENTY)
            .unwrap();
        first
            .keep(&one, Size::Small, b"never kept", PLENTY)
            .unwrap();
        fs::write(first.dir.join("unfinished one"), b"scr").unwrap();
        fs::write(first.dir.join("something else"), b"?").unwrap();
        // The same after Pica was closed.
        for cache in [&first, &cache(temp.path())] {
            let find = |file: &File, size| {
                let found = cache.find(file, size)?;
                Some(String::from_utf8(found).unwrap())
            };
            assert_eq!(find(&one, Size::Screen(90)).unwrap(), "screen");
            assert_eq!(find(&one, Size::Screen(100)).unwrap(), "screen");
            assert_eq!(find(&one, Size::Screen(101)).unwrap(), "every pixel");
            assert_eq!(find(&one, Size::Full(9)).unwrap(), "every pixel");
            assert_eq!(cache.best(&one).unwrap(), b"every pixel");
            // It has changed since, is in another library, or is another one.
            for other in [file(1, "one", 6), file(2, "one", 5), file(1, "two", 5)] {
                assert!(find(&other, Size::Screen(1)).is_none());
                assert!(cache.best(&other).is_none());
            }
            assert_eq!(cache.bytes(), 17);
        }
        // Without what was never finished.
        assert_eq!(files(&first), 3);
        let names = fs::read_dir(&first.dir).unwrap().flatten();
        let mut names = names.map(|file| file.file_name().into_string().unwrap());
        assert!(names.all(|name| !name.contains("one") && !name.contains('.')));
    }

    #[test]
    fn what_nobody_looks_at_makes_room() {
        let temp = tempfile::tempdir().unwrap();
        let first = cache(temp.path());
        let pause = || std::thread::sleep(Duration::from_millis(3));
        let keep = |cache: &Cache, node: &str, bytes: usize, free| {
            pause();
            let picture = vec![7; bytes];
            let file = file(1, node, 0);
            cache.keep(&file, Size::Screen(9), &picture, free).unwrap();
        };
        let there = |cache: &Cache, nodes: &[&str]| {
            pause();
            let is_there = |node: &&&str| {
                let kept = cache.kept();
                kept.as_ref().unwrap().of.contains_key(&key(1, node))
            };
            let left: Vec<&str> = nodes.iter().filter(is_there).copied().collect();
            assert_eq!(files(cache), left.len());
            left.join(" ")
        };
        for node in ["a", "b", "c"] {
            keep(&first, node, 300, PLENTY);
        }
        assert!(first.find(&file(1, "a", 0), Size::Screen(9)).is_some());
        // The order stays after Pica was closed.
        let again = cache(temp.path());
        keep(&again, "d", 300, PLENTY);
        assert_eq!(there(&again, &["a", "b", "c", "d"]), "a c d");
        assert_eq!(again.bytes(), 900);
        // Two have to go for a larger one, and one that's too large isn't kept.
        keep(&again, "e", 600, PLENTY);
        assert_eq!(there(&again, &["a", "c", "d", "e"]), "d e");
        keep(&again, "f", 1001, PLENTY);
        assert_eq!(there(&again, &["d", "e", "f"]), "d e");
        // The same one twice takes no more room.
        keep(&again, "e", 500, PLENTY);
        assert_eq!(
            (there(&again, &["d", "e"]), again.bytes()),
            ("d e".into(), 800)
        );

        // When the disk is almost full, others need the room more.
        keep(&again, "g", 100, SPARE - 100);
        assert_eq!(there(&again, &["d", "e", "g"]), "e g");
        keep(&again, "h", 10, SPARE - 1000);
        assert_eq!(
            (there(&again, &["e", "g", "h"]), again.bytes()),
            ("".into(), 0)
        );

        // Somebody else has deleted a file.
        keep(&again, "i", 100, PLENTY);
        fs::remove_dir_all(&again.dir).unwrap();
        assert!(again.find(&file(1, "i", 0), Size::Screen(9)).is_none());
        assert_eq!(again.bytes(), 0);
        keep(&again, "i", 100, PLENTY);
        assert!(again.find(&file(1, "i", 0), Size::Screen(9)).is_some());
    }

    #[test]
    fn pictures_go_with_their_photo_or_library() {
        let temp = tempfile::tempdir().unwrap();
        let cache = cache(temp.path());
        for (volume, node) in [(1, "a"), (1, "b"), (2, "a"), (2, "c")] {
            let file = file(volume, node, 0);
            for size in [Size::Screen(5), Size::Full(5)] {
                cache.keep(&file, size, b"12345", PLENTY).unwrap();
            }
        }
        cache.forget(1, "a");
        cache.forget(1, "nothing");
        assert_eq!((files(&cache), cache.bytes()), (6, 30));
        cache.forget_all(2);
        assert_eq!((files(&cache), cache.bytes()), (2, 10));
        assert!(cache.best(&file(1, "b", 0)).is_some());
    }
}
