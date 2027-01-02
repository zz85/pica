//! Photos on the GPU, loaded before they're asked for.

use anyhow::Result;
use pica_edit::{Developer, LARGEST, Original, Print, Scene};
use pica_library::{
    clips::Screen,
    media::Opened,
    priority,
    stats::{Measure, Stats},
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

/// Decoding uses several cores by itself, so more at once would only delay the
/// photo that's being looked at.
const LARGE: usize = 2;
/// One more, so that thumbnails never wait for large photos on their way from the
/// cloud.
const LOADERS: usize = LARGE + 1;

/// How much of a photo is loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Detail {
    /// The thumbnail. Takes a few milliseconds.
    Thumb,
    /// Enough to fill the window.
    Screen,
    Full,
}

pub type Want = (u32, Detail);

pub struct Picture {
    /// Size of the photo, which this may be a smaller version of.
    pub full: (u32, u32),
    /// Longest side of this version.
    pub longest: u32,
    pub detail: Detail,
    /// The original can't be opened now, so there won't be more detail.
    pub limited: bool,
    /// With and without the edit.
    pub after: Print,
    pub before: Print,
    /// For the overview, which is drawn in the same frame as the photo.
    pub map: Print,
    pub original: Original,
    /// This is a larger version that was made of the photo, and `before` shows what the photo
    /// has by itself.
    pub has_own: bool,
    /// Its size has changed, so this only stays until the new one is there.
    stale: bool,
}

impl Picture {
    /// One that there's no more detail of.
    fn new(developer: &Developer, original: Original, full: (u32, u32)) -> Self {
        Self {
            full,
            longest: full.0.max(full.1),
            detail: Detail::Full,
            limited: false,
            after: developer.print(&original),
            before: developer.print(&original),
            map: developer.print(&original),
            original,
            has_own: false,
            stale: false,
        }
    }

    /// One of the three, for a photo that's there more than once.
    pub fn print(&mut self, number: usize) -> Option<&mut Print> {
        match number {
            0 => Some(&mut self.after),
            1 => Some(&mut self.before),
            2 => Some(&mut self.map),
            _ => None,
        }
    }
}

/// A video, as it is right now.
struct Film {
    /// It has shown something.
    lit: Arc<AtomicBool>,
    picture: Picture,
}

pub struct Pictures {
    ready: HashMap<u32, Picture>,
    /// Those that play, which take the place of their pictures.
    films: HashMap<u32, Film>,
    failed: HashMap<u32, String>,
    /// How near things are, for photos that are blurred.
    scenes: HashMap<u32, Arc<Scene>>,
    shared: Arc<Shared>,
    loaded: Receiver<Loaded>,
    developer: Arc<Developer>,
}

struct Loaded {
    photo: u32,
    detail: Detail,
    /// When it was begun, by [`Wanted::turn`].
    turn: u64,
    /// The last one is what the photo has by itself, if it's a larger version.
    result: Result<(Opened, Original, Option<Original>)>,
}

#[derive(Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
    /// What [`Detail::Screen`] means in pixels.
    screen: AtomicU32,
}

#[derive(Default)]
struct Wanted {
    /// Most wanted first.
    list: Vec<Want>,
    loading: Vec<Want>,
    quit: bool,
    /// Counts how often a photo turned out to be something else, and when each did.
    turn: u64,
    renewed: HashMap<u32, u64>,
}

impl Wanted {
    /// Whether the photo has changed since that turn.
    fn is_over(&self, photo: u32, turn: u64) -> bool {
        self.renewed.get(&photo).is_some_and(|now| turn < *now)
    }
}

impl Pictures {
    /// `ready` is called from another thread when a picture has been loaded.
    pub fn new(
        developer: &Arc<Developer>,
        stats: &Arc<Stats>,
        open: impl Fn(u32, Option<u32>) -> Result<Opened> + Send + Sync + 'static,
        ready: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let (send, loaded) = channel();
        let (open, ready) = (Arc::new(open), Arc::new(ready));
        for _ in 0..LOADERS {
            let (shared, developer) = (shared.clone(), developer.clone());
            let stats = stats.clone();
            let (open, ready, send) = (open.clone(), ready.clone(), send.clone());
            thread::spawn(move || {
                priority::loading();
                shared.load((&developer, &stats), &*open, &*ready, &send);
            });
        }
        Self {
            ready: HashMap::new(),
            films: HashMap::new(),
            failed: HashMap::new(),
            scenes: HashMap::new(),
            shared,
            loaded,
            developer: developer.clone(),
        }
    }

    pub fn developer(&self) -> &Arc<Developer> {
        &self.developer
    }

    /// Says what to have, most wanted first. Forgets every other photo.
    pub fn want(&mut self, list: &[Want], screen: u32) {
        self.shared.screen.store(screen, Ordering::Relaxed);
        self.receive();
        let listed = |photo: &u32| list.iter().any(|want| want.0 == *photo);
        self.ready.retain(|photo, _| listed(photo));
        self.failed.retain(|photo, _| listed(photo));
        self.films.retain(|photo, _| listed(photo));
        self.scenes.retain(|photo, _| listed(photo));
        let most = |photo: u32| list.iter().filter(|w| w.0 == photo).map(|w| w.1).max();
        let missing = |(photo, detail): &Want| match self.ready.get(photo) {
            // It's good enough until there's all of what's needed.
            Some(picture) if picture.stale => most(*photo) == Some(*detail),
            Some(picture) => picture.detail < *detail && !picture.limited,
            None => !self.failed.contains_key(photo),
        };
        let list: Vec<Want> = list.iter().copied().filter(missing).collect();
        let mut wanted = self.shared.wanted.lock().unwrap();
        if wanted.list != list {
            wanted.list = list;
            self.shared.changed.notify_all();
        }
    }

    /// Loads a photo again that has become larger or smaller. Until that's done, it looks the
    /// way it did.
    pub fn renew(&mut self, photo: u32, full: (u32, u32)) {
        {
            let wanted = &mut *self.shared.wanted.lock().unwrap();
            wanted.turn += 1;
            wanted.renewed.insert(photo, wanted.turn);
        }
        if let Some(picture) = self.ready.get_mut(&photo) {
            (picture.full, picture.stale) = (full, true);
        }
    }

    /// Takes in what has been loaded. Returns the photos.
    pub fn receive(&mut self) -> Vec<u32> {
        let mut photos = Vec::new();
        while let Ok(loaded) = self.loaded.try_recv() {
            let Loaded {
                photo,
                detail,
                turn,
                result,
            } = loaded;
            if self.shared.wanted.lock().unwrap().is_over(photo, turn) {
                continue;
            }
            photos.push(photo);
            let (opened, mut original, own) = match result {
                Ok(both) => both,
                Err(error) => {
                    // What's there already is better than nothing.
                    match self.ready.get_mut(&photo) {
                        Some(picture) => (picture.limited, picture.stale) = (true, false),
                        None => _ = self.failed.insert(photo, format!("{error:#}")),
                    }
                    continue;
                }
            };
            // It was asked for while this was on its way.
            match (self.scenes.get(&photo), opened.scene) {
                (_, Some(scene)) => _ = self.scenes.insert(photo, scene),
                (Some(scene), None) => self.developer.sound(&mut original, scene),
                (None, None) => {}
            }
            let whole = opened.original && (original.width, original.height) == opened.full;
            let mut picture = Picture {
                longest: original.width.max(original.height),
                detail: if whole { Detail::Full } else { detail },
                limited: !opened.original && detail > Detail::Thumb,
                ..Picture::new(&self.developer, original, opened.full)
            };
            if let Some(own) = own {
                picture.before = self.developer.print(&own);
                picture.has_own = true;
            }
            let better = |old: &Picture| old.detail > picture.detail && !old.stale;
            if !self.ready.get(&photo).is_some_and(better) {
                self.ready.insert(photo, picture);
            }
        }
        photos
    }

    /// Whether it's known how near things in a photo are.
    pub fn scene(&self, photo: u32) -> Option<&Arc<Scene>> {
        self.scenes.get(&photo)
    }

    /// Says how near things in a photo are, as its edit blurs it from now on.
    pub fn sound(&mut self, photo: u32, scene: Arc<Scene>) {
        if let Some(picture) = self.ready.get_mut(&photo) {
            self.developer.sound(&mut picture.original, &scene);
            picture.after = self.developer.print(&picture.original);
            picture.map = self.developer.print(&picture.original);
        }
        self.scenes.insert(photo, scene);
    }

    pub fn get(&mut self, photo: u32) -> Option<&mut Picture> {
        match self.films.get_mut(&photo) {
            Some(film) if film.lit.load(Ordering::Acquire) => Some(&mut film.picture),
            _ => self.ready.get_mut(&photo),
        }
    }

    /// Whether a video has shown something.
    pub fn is_lit(&self, photo: u32) -> bool {
        let film = self.films.get(&photo);
        film.is_some_and(|film| film.lit.load(Ordering::Acquire))
    }

    /// Makes room for a video whose pictures have this size, and `full` if they weren't made
    /// smaller. Returns what shows them, on any thread. The first one takes the place of the
    /// picture that stands for the video. If it's the moving part of a photo, it's shown just
    /// like that, edits and all.
    pub fn screen(
        &mut self,
        (photo, live): (u32, bool),
        full: (u32, u32),
        size: (u32, u32),
    ) -> Result<Screen> {
        let still = self.ready.get(&photo).filter(|_| live);
        let (moving, original) = self
            .developer
            .moving(size, still.map(|still| &still.original))?;
        // It has fewer pixels, and a few are missing at the edges.
        let shape = |(width, height): (u32, u32)| width as f64 / height as f64;
        let alike = |still: &(u32, u32)| (shape(*still) / shape(full) - 1.0).abs() < 0.05;
        let full = still.map(|still| still.full).filter(alike).unwrap_or(full);
        let lit = Arc::new(AtomicBool::new(false));
        let film = Film {
            lit: lit.clone(),
            picture: Picture::new(&self.developer, original, full),
        };
        self.films.insert(photo, film);
        let developer = self.developer.clone();
        Ok(Box::new(move |surface| {
            developer.show(&moving, surface)?;
            lit.store(true, Ordering::Release);
            Ok(())
        }))
    }

    /// As if a video had shown something.
    #[cfg(test)]
    pub fn light(&mut self, photo: u32) {
        let size = (60, 40);
        drop(self.screen((photo, false), size, size).unwrap());
        self.films[&photo].lit.store(true, Ordering::Release);
    }

    /// Shows the picture that stands for a video again.
    pub fn rewind(&mut self, photo: u32) {
        self.films.remove(&photo);
    }

    /// Whether more detail of a photo is on its way.
    pub fn is_loading(&self, photo: u32) -> bool {
        let wanted = self.shared.wanted.lock().unwrap();
        let mut all = wanted.list.iter().chain(&wanted.loading);
        all.any(|want| want.0 == photo && want.1 > Detail::Thumb)
    }

    /// Whether anything is on its way.
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        let wanted = self.shared.wanted.lock().unwrap();
        !wanted.list.is_empty() || !wanted.loading.is_empty()
    }

    /// Why a photo can't be shown.
    pub fn failure(&self, photo: u32) -> Option<&str> {
        self.failed.get(&photo).map(String::as_str)
    }

    /// Tries again to open what couldn't be. A drive may have been plugged in.
    pub fn retry(&mut self) {
        self.failed.clear();
        for picture in self.ready.values_mut() {
            picture.limited = false;
        }
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        self.shared.wanted.lock().unwrap().quit = true;
        self.shared.changed.notify_all();
    }
}

impl Shared {
    fn next(&self) -> Option<(Want, u64)> {
        let mut wanted = self.wanted.lock().unwrap();
        loop {
            if wanted.quit {
                return None;
            }
            let is_large = |want: &&Want| want.1 > Detail::Thumb;
            let full = wanted.loading.iter().filter(is_large).count() >= LARGE;
            let free = |want: &&Want| !wanted.loading.contains(want) && !(full && is_large(want));
            if let Some(&want) = wanted.list.iter().find(free) {
                wanted.loading.push(want);
                return Some((want, wanted.turn));
            }
            wanted = self.changed.wait(wanted).unwrap();
        }
    }

    fn load(
        &self,
        (developer, stats): (&Developer, &Stats),
        open: &dyn Fn(u32, Option<u32>) -> Result<Opened>,
        ready: &dyn Fn(),
        send: &Sender<Loaded>,
    ) {
        while let Some((want, turn)) = self.next() {
            let (photo, detail) = want;
            let longest = match detail {
                Detail::Thumb => None,
                Detail::Screen => Some(self.screen.load(Ordering::Relaxed)),
                Detail::Full => Some(LARGEST),
            };
            let result = open(photo, longest).and_then(|mut opened| {
                let load = || developer.load(&opened.pixels);
                let mut original = stats.time(Measure::ToGpu, load)?;
                if let Some(scene) = &opened.scene {
                    developer.sound(&mut original, scene);
                }
                // It's on the GPU now.
                opened.pixels.rgba = Vec::new();
                let own = opened.own.take();
                let own = own.map(|own| developer.load(&own)).transpose()?;
                Ok((opened, original, own))
            });
            {
                let mut wanted = self.wanted.lock().unwrap();
                wanted.loading.retain(|w| *w != want);
                // If the photo has changed since, it's wanted again.
                if !wanted.is_over(photo, turn) {
                    wanted.list.retain(|w| *w != want);
                }
            }
            // Another large one may have waited for this.
            self.changed.notify_all();
            let loaded = Loaded {
                photo,
                detail,
                turn,
                result,
            };
            if send.send(loaded).is_err() {
                return;
            }
            ready();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use pica_edit::{Gpu, Pixels};
    use std::time::{Duration, Instant};

    fn wait(pictures: &mut Pictures, done: impl Fn(&mut Pictures) -> bool) {
        let started = Instant::now();
        while !done(pictures) {
            assert!(started.elapsed() < Duration::from_secs(20), "never loaded");
            pictures.receive();
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_photo_with_more_pixels_takes_the_place_of_the_one_before() {
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let developer = Arc::new(Developer::new(&Gpu::new().unwrap(), format));
        let (large, held) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(())));
        let begun = Arc::new(AtomicU32::new(0));
        let (is_large, door, count) = (large.clone(), held.clone(), begun.clone());
        let open = move |_: u32, longest: Option<u32>| {
            let large = is_large.load(Ordering::SeqCst);
            count.fetch_add(1, Ordering::SeqCst);
            drop(door.lock().unwrap());
            let full = if large { 600 } else { 300 };
            let width = longest.map_or(60, |longest| longest.min(full));
            let pixels = |width| Pixels::from_fn(width, width / 2, |_, _| [9, 9, 9]);
            Ok(Opened {
                pixels: pixels(width),
                full: (full, full / 2),
                original: longest.is_some(),
                own: (large && longest.is_some()).then(|| pixels(300)),
                scene: None,
            })
        };
        let mut pictures = Pictures::new(&developer, &Arc::default(), open, || {});
        let list = [(1, Detail::Thumb), (1, Detail::Full)];
        pictures.want(&list, 200);
        wait(&mut pictures, |p| {
            p.get(1).is_some_and(|p| p.detail == Detail::Full)
        });
        assert!(!pictures.get(1).unwrap().has_own);

        // What was there stays until all of the new one is, also if somebody looks closer.
        let door = held.lock().unwrap();
        large.store(true, Ordering::SeqCst);
        pictures.renew(1, (600, 300));
        pictures.want(&list, 200);
        pictures.receive();
        let old = pictures.get(1).unwrap();
        assert_eq!((old.longest, old.full), (300, (600, 300)));
        drop(door);
        wait(&mut pictures, |p| {
            let now = p.get(1).unwrap();
            assert!(now.longest >= 300, "less than there was");
            now.longest == 600
        });
        let new = pictures.get(1).unwrap();
        assert!(new.has_own && new.detail == Detail::Full && !new.limited);
        pictures.want(&list, 200);
        assert!(pictures.shared.wanted.lock().unwrap().list.is_empty());

        // And back. What was still being loaded before that is of no use.
        let door = held.lock().unwrap();
        let before = begun.load(Ordering::SeqCst);
        pictures.renew(1, (600, 300));
        pictures.want(&list, 200);
        let started = Instant::now();
        while begun.load(Ordering::SeqCst) == before {
            assert!(started.elapsed() < Duration::from_secs(20), "never begun");
            thread::sleep(Duration::from_millis(2));
        }
        large.store(false, Ordering::SeqCst);
        pictures.renew(1, (300, 150));
        pictures.want(&list, 200);
        drop(door);
        wait(&mut pictures, |p| p.get(1).unwrap().longest == 300);
        assert!(!pictures.get(1).unwrap().has_own);
    }

    #[test]
    fn loads_what_is_wanted_and_forgets_the_rest() {
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let developer = Arc::new(Developer::new(&Gpu::new().unwrap(), format));
        // Photo 3 has only a thumbnail, and photo 4 is broken.
        let open = |photo: u32, longest: Option<u32>| {
            if photo == 4 {
                bail!("broken");
            }
            let longest = longest.filter(|_| photo != 3);
            let width = longest.map_or(60, |longest| longest.min(600));
            Ok(Opened {
                pixels: Pixels::from_fn(width, width / 2, |_, _| [9, 9, 9]),
                full: (600, 300),
                original: longest.is_some(),
                own: None,
                scene: None,
            })
        };
        let mut pictures = Pictures::new(&developer, &Arc::default(), open, || {});
        let list = [
            (1, Detail::Thumb),
            (1, Detail::Screen),
            (2, Detail::Thumb),
            (3, Detail::Screen),
            (4, Detail::Thumb),
        ];
        pictures.want(&list, 200);
        wait(&mut pictures, |p| {
            let sharp = p.get(1).is_some_and(|p| p.detail == Detail::Screen);
            sharp && p.get(2).is_some() && p.get(3).is_some() && p.failure(4).is_some()
        });
        let one = pictures.get(1).unwrap();
        assert_eq!(
            (one.longest, one.full, one.limited),
            (200, (600, 300), false)
        );
        assert!(pictures.get(3).unwrap().limited);

        // More of one photo, and no other.
        pictures.want(&[(1, Detail::Full)], 200);
        assert!(pictures.get(2).is_none() && pictures.failure(4).is_none());
        wait(&mut pictures, |p| p.get(1).unwrap().detail == Detail::Full);
        assert_eq!(pictures.get(1).unwrap().longest, 600);
        // Nothing left to do.
        pictures.want(&[(1, Detail::Screen)], 200);
        assert!(pictures.shared.wanted.lock().unwrap().list.is_empty());
    }
}
