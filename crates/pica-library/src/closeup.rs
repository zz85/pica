//! Large pictures of photos that are only in the cloud, and the videos there that were
//! just watched.

use crate::{
    cache::Cache,
    library::Shared,
    log::{Line, Topic},
    media::{self, Opened},
    sharpen::{self, File},
    stats::Measure,
    transfers::Original,
};
use anyhow::Result;
use pica_cloud::Size;
use pica_edit::Pixels;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};

/// Bytes kept in memory, so that going back to a photo doesn't fetch it again.
const ROOM: usize = 256 << 20;
/// Bytes of videos that stay until Pica quits, for the same reason. The last one does even
/// if it's larger.
const VIDEOS: u64 = 1 << 30;

struct Closeup {
    file: File,
    size: Size,
    jpeg: Arc<Vec<u8>>,
}

/// A whole video.
struct Reel {
    file: File,
    original: Original,
    bytes: u64,
}

/// The last ones that were fetched.
pub struct Closeups {
    /// Newest last.
    memory: Mutex<VecDeque<Closeup>>,
    disk: Cache,
    /// Newest last.
    videos: Mutex<VecDeque<Reel>>,
}

impl Closeups {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            memory: Mutex::default(),
            disk: Cache::new(dir),
            videos: Mutex::default(),
        }
    }

    /// Lets go of everything that was fetched of a file, because it's different now, or
    /// shouldn't be lying around.
    pub fn forget(&self, volume: i64, node: &str) {
        let mut all = self.memory.lock().unwrap();
        all.retain(|closeup| (closeup.file.0, closeup.file.1.as_str()) != (volume, node));
        drop(all);
        self.disk.forget(volume, node);
        let mut videos = self.videos.lock().unwrap();
        videos.retain(|reel| (reel.file.0, reel.file.1.as_str()) != (volume, node));
    }

    /// The same for a whole cloud library.
    pub fn forget_all(&self, volume: i64) {
        let mut all = self.memory.lock().unwrap();
        all.retain(|closeup| closeup.file.0 != volume);
        drop(all);
        self.disk.forget_all(volume);
        let mut videos = self.videos.lock().unwrap();
        videos.retain(|reel| reel.file.0 != volume);
    }

    pub fn forget_videos(&self) {
        self.videos.lock().unwrap().clear();
    }

    /// A video that was watched before.
    pub fn video(&self, files: &[File]) -> Option<Original> {
        let mut all = self.videos.lock().unwrap();
        let at = all.iter().position(|reel| files.contains(&reel.file))?;
        let found = all.remove(at)?;
        let original = found.original.clone();
        all.push_back(found);
        Some(original)
    }

    /// Keeps one for a while.
    pub fn keep_video(&self, file: File, original: &Original) {
        let bytes = original.file.metadata().map_or(0, |about| about.len());
        let mut all = self.videos.lock().unwrap();
        all.retain(|reel| reel.file != file);
        all.push_back(Reel {
            file,
            original: original.clone(),
            bytes,
        });
        let mut bytes: u64 = all.iter().map(|reel| reel.bytes).sum();
        while bytes > VIDEOS
            && all.len() > 1
            && let Some(oldest) = all.pop_front()
        {
            bytes -= oldest.bytes;
        }
    }

    /// Keeps a whole photo on the disk, if there's room.
    pub fn keep_original(&self, file: &File, photo: &[u8], free: u64) {
        // Without it, it's fetched again when somebody needs it.
        let _ = self.disk.keep(file, Size::Full(0), photo, free);
    }

    /// Opens a photo that was fetched before.
    pub fn open(&self, files: &[File], longest: u32) -> Option<Pixels> {
        let find = |file| self.disk.find(file, Size::Screen(longest));
        let jpeg = files.iter().find_map(find)?;
        media::open_picture(&jpeg, longest).ok()
    }

    /// Bytes on the disk.
    pub fn bytes(&self) -> u64 {
        self.disk.bytes()
    }

    fn find(&self, file: &File, size: Size) -> Option<Arc<Vec<u8>>> {
        let mut all = self.memory.lock().unwrap();
        let at = all.iter().position(|c| c.file == *file && c.size == size)?;
        let found = all.remove(at)?;
        let jpeg = found.jpeg.clone();
        all.push_back(found);
        Some(jpeg)
    }

    fn keep(&self, file: &File, size: Size, jpeg: &Arc<Vec<u8>>) {
        let mut all = self.memory.lock().unwrap();
        all.push_back(Closeup {
            file: file.clone(),
            size,
            jpeg: jpeg.clone(),
        });
        let mut bytes: usize = all.iter().map(|closeup| closeup.jpeg.len()).sum();
        while bytes > ROOM
            && let Some(oldest) = all.pop_front()
        {
            bytes -= oldest.jpeg.len();
        }
    }
}

/// Whether two shapes are the same, but one of them lies on its side.
pub fn is_turned((width, height): (u32, u32), shape: f32) -> bool {
    let own = width as f32 / height.max(1) as f32;
    let far = |a: f32, b: f32| (a / b).ln().abs();
    far(own, 1.0 / shape) < 0.03 && far(own, shape) > 0.06
}

/// Opens a photo from the cloud. `longest` limits its longest side, and `full` is
/// how large it is, if that's known. What's `private` isn't written to the disk.
pub fn open(
    shared: &Shared,
    files: &[File],
    longest: Option<u32>,
    full: Option<(u32, u32)>,
    private: bool,
) -> Result<Opened> {
    let most = full.map_or(pica_edit::LARGEST, |(width, height)| width.max(height));
    let size = match longest {
        None => Size::Small,
        Some(longest) if longest < most => Size::Screen(longest),
        Some(_) => Size::Full(most),
    };
    let started = Instant::now();
    let closeups = &shared.closeups;
    let decode = |jpeg: &[u8]| media::open_picture(jpeg, pica_edit::LARGEST);
    // Whether it's as large as it should be, or only what there is.
    let mut enough = true;
    let in_memory = files.iter().find_map(|file| closeups.find(file, size));
    let on_disk = || {
        let mut all = files.iter();
        all.find_map(|file| Some((file, closeups.disk.find(file, size)?)))
    };
    let kept = match in_memory {
        Some(jpeg) => Some((decode(&jpeg)?, Measure::OpenMemory)),
        None => on_disk().and_then(|(file, jpeg)| match decode(&jpeg) {
            Ok(pixels) => {
                closeups.keep(file, size, &Arc::new(jpeg));
                Some((pixels, Measure::OpenDisk))
            }
            Err(_) => {
                // Something has happened to it.
                closeups.disk.forget(file.0, &file.1);
                None
            }
        }),
    };
    let (pixels, from) = match kept {
        Some(kept) => kept,
        None => match sharpen::fetch(shared, files, size, true) {
            Ok((file, jpeg)) => {
                let pixels = decode(&jpeg)?;
                let jpeg = Arc::new(jpeg);
                if size != Size::Small {
                    closeups.keep(file, size, &jpeg);
                }
                if !private {
                    let kept = closeups.disk.keep(file, size, &jpeg, shared.room());
                    // It can be looked at all the same.
                    if let Err(error) = kept {
                        let words = format!("A picture isn't kept on the disk. {error:#}");
                        let line = Line::new(Topic::Problem, "Pica", words);
                        shared.stats.log.add(line);
                    }
                }
                (pixels, Measure::OpenCloud)
            }
            Err(why) => {
                // Without a connection, a smaller one is better than the thumbnail.
                let best = files.iter().find_map(|file| closeups.disk.best(file));
                let pixels = best.and_then(|jpeg| decode(&jpeg).ok()).ok_or(why)?;
                enough = false;
                (pixels, Measure::OpenDisk)
            }
        },
    };
    let took = started.elapsed();
    shared.stats.note(from, took);
    let who = match from {
        Measure::OpenMemory => Some("Memory"),
        Measure::OpenDisk => Some("Kept"),
        _ => None,
    };
    if let Some(who) = who {
        let name = shared.name_of(files[0].0, &files[0].1);
        let words = format!("{name}, {} × {}", pixels.width, pixels.height);
        let line = Line::new(Topic::App, who, words);
        shared.stats.log.add(line.took(took));
    }
    let shape = pixels.width as f32 / pixels.height as f32;
    let full = match full {
        Some((width, height)) if is_turned((width, height), shape) => (height, width),
        Some(full) => full,
        None => (pixels.width, pixels.height),
    };
    Ok(Opened {
        pixels,
        full,
        original: longest.is_some() && enough,
        own: None,
        scene: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Stamp;

    #[test]
    fn turned_sizes_are_noticed() {
        assert!(is_turned((4032, 3024), 0.75));
        assert!(is_turned((3024, 4032), 1.335));
        assert!(!is_turned((4032, 3024), 1.333));
        // As good as square, or another shape altogether.
        assert!(!is_turned((1000, 1000), 1.0));
        assert!(!is_turned((1010, 1000), 0.99));
        assert!(!is_turned((4032, 3024), 0.5));
    }

    #[test]
    fn the_oldest_are_forgotten_first() {
        let closeups = Closeups::new(PathBuf::new());
        let stamp = Stamp {
            size: 1,
            modified: 1,
        };
        let file = |i: usize| (1, i.to_string(), stamp);
        let large = Arc::new(vec![0; ROOM / 3]);
        for i in 0..3 {
            closeups.keep(&file(i), Size::Screen(9), &large);
        }
        // Looking at one counts as new.
        assert!(closeups.find(&file(0), Size::Screen(9)).is_some());
        assert!(closeups.find(&file(0), Size::Full(9)).is_none());
        closeups.keep(&file(3), Size::Screen(9), &large);
        let there = |i| closeups.find(&file(i), Size::Screen(9)).is_some();
        assert_eq!([0, 1, 2, 3].map(there), [true, false, true, true]);
    }
}
