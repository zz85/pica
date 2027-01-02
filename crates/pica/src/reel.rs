//! Draws a slideshow picture by picture for a video, as fast as it can.
//!
//! It's the same slideshow as on screen. Only time is different: it stands still while
//! a photo loads, so that every one of them is there and sharp when it's due.

use crate::{
    pictures::{Detail, Pictures},
    slides::{Choice, Phase, Slides, heard},
};
use anyhow::{Context as _, Result, bail};
use pica_edit::{Depth, Developer, Gpu};
use pica_grid::Area;
use pica_library::{
    Journey, Told,
    clips::{Clip, Reading},
    log::{Line, Topic},
    media::Opened,
    music::{SAMPLES, Songs},
    priority,
    stats::Stats,
    subject::Subject,
    video::{Heard, RATE, Video},
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

/// What to make.
pub struct Order {
    /// In the order they were given, which is that of the video unless they're shuffled.
    pub photos: Vec<u32>,
    pub choice: Choice,
    /// For shuffling.
    pub seed: u64,
    /// In pixels.
    pub size: (u32, u32),
    pub folder: PathBuf,
    pub name: String,
    /// What's heard, over and over until it ends. Without any, it's the videos among the
    /// photos.
    pub songs: Vec<PathBuf>,
    /// But not those either.
    pub quiet: bool,
}

type Look = dyn Fn(u32) -> Result<Option<Subject>> + Send;
type Gauge = dyn Fn(u32) -> Result<Depth> + Send;
type Open = dyn Fn(u32, Option<u32>) -> Result<Opened> + Send + Sync;
type Film = dyn Fn(u32, &Journey) -> Result<Clip> + Send + Sync;

/// What there is to know about photos.
pub struct Supply {
    pub open: Box<Open>,
    pub look: Box<Look>,
    /// Says how near everything in a photo is.
    pub gauge: Box<Gauge>,
    pub about: Box<dyn Fn(u32) -> Told + Send>,
    /// Opens a video, which may have to come from the cloud first.
    pub film: Arc<Film>,
    pub stats: Arc<Stats>,
}

/// What goes on between those who make a video and those who wait for it.
#[derive(Default)]
pub struct Talk {
    stop: AtomicBool,
    /// Photos that aren't there any more.
    dropped: Mutex<HashSet<u32>>,
    /// The number of the photo it's at, and how much is done, from 0 to 1.
    at: Mutex<(usize, f64)>,
}

impl Talk {
    /// Nobody wants it any more.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Others may get the numbers of these.
    pub fn forget(&self, photos: &HashSet<u32>) {
        self.dropped.lock().unwrap().extend(photos);
    }

    pub fn at(&self) -> (usize, f64) {
        *self.at.lock().unwrap()
    }
}

/// A video that's done.
#[derive(Clone, Debug)]
pub struct Made {
    pub path: PathBuf,
    pub seconds: f64,
    pub bytes: u64,
    /// How many photos couldn't be opened, so that they aren't in it.
    pub missing: usize,
    /// And of how many there's only a small version.
    pub blurred: usize,
}

/// Makes a video. There's none if it's stopped. `tell` is called when it's a bit further.
pub fn make(order: Order, supply: Supply, talk: &Talk, tell: &dyn Fn()) -> Result<Option<Made>> {
    priority::loading();
    let started = Instant::now();
    let Order { size, .. } = order;
    // Nobody should find out at the end that something is wrong with them.
    let is_video = |photo: &u32| (supply.about)(*photo).seconds.is_some();
    let heard = match &order.songs[..] {
        [] if !order.quiet && order.photos.iter().any(is_video) => Heard::Own,
        [] => Heard::Nothing,
        songs => Heard::Songs(Songs::open(songs)?),
    };
    let speaks = matches!(heard, Heard::Own);
    // In the order of bytes that the video wants.
    let format = wgpu::TextureFormat::Bgra8UnormSrgb;
    let developer = Arc::new(Developer::new(&Gpu::new()?, format));
    let canvas = developer.canvas(size)?;
    for mix in order.choice.effect.mixes() {
        developer.warm(mix);
    }
    if order.choice.deep {
        developer.warm_reliefs();
    }
    // That can take seconds while the Mac is busy, and if the app is quit meanwhile,
    // there's no file yet that would be left behind.
    if talk.is_stopped() {
        return Ok(None);
    }
    let mut video = Video::create(&order.folder, &order.name, size, heard)?;
    let (came, news) = channel();
    let mut films = Films {
        open: supply.film,
        longest: size.0.max(size.1),
        reels: HashMap::new(),
        came: came.clone(),
    };
    let mut pictures = Pictures::new(&developer, &supply.stats, supply.open, move || {
        let _ = came.send(());
    });
    let mut show = Slides::once(order.photos, order.choice, order.seed, supply.about);
    let screen = Area {
        x: 0.0,
        y: 0.0,
        width: size.0 as f64,
        height: size.1 as f64,
    };
    let (step, longest) = (1.0 / RATE as f64, size.0.max(size.1));
    let (mut moved, mut told, mut blurred) = (true, 0.0, HashSet::new());
    loop {
        let dropped = std::mem::take(&mut *talk.dropped.lock().unwrap());
        if !dropped.is_empty() {
            show.forget(&dropped);
        }
        let mut room = (&mut pictures, &mut films, &news);
        let eyes = (&*supply.look, &*supply.gauge);
        let Some(fresh) = wait(&mut show, &mut room, eyes, (step, longest), talk) else {
            return Ok(None);
        };
        let moves = show.tick(step, &mut pictures, screen);
        films.show(&show);
        if show.phase >= Phase::Leaving || show.is_hopeless() {
            break;
        }
        let Some(photo) = show.photo() else {
            continue;
        };
        video.ends_in(show.left());
        if speaks {
            let mut samples = vec![0.0; 2 * (SAMPLES / RATE) as usize];
            films.hear(&show, &mut samples);
            video.hear(&samples);
        }
        if fresh || moves || moved {
            show.prepare(&developer, &mut pictures);
            let draw = |pass: &mut wgpu::RenderPass| {
                show.draw(pass, &developer, &mut pictures, size);
            };
            developer.draw_on(&canvas, draw, |bytes, row| {
                video.add(|pixels, wide| {
                    for (to, from) in pixels.chunks_mut(wide).zip(bytes.chunks(row)) {
                        let both = to.len().min(from.len());
                        to[..both].copy_from_slice(&from[..both]);
                    }
                })
            })??;
            let small = pictures.get(photo).filter(|picture| picture.limited);
            if small.is_some_and(|small| is_blurred(small.longest, small.full, longest)) {
                blurred.insert(photo);
            }
        } else {
            video.again()?;
        }
        moved = moves;
        let far = show.progress();
        if far - told > 0.002 || told == 0.0 {
            told = far;
            *talk.at.lock().unwrap() = (show.place().0, far);
            tell();
        }
    }
    let seconds = video.seconds();
    if seconds == 0.0 {
        bail!("None of the photos can be opened now");
    }
    let path = video.finish()?;
    let bytes = path.metadata().context("it isn't there")?.len();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let line = Line::new(Topic::App, "Video", name).bytes(bytes);
    supply.stats.log.add(line.took(started.elapsed()));
    Ok(Some(Made {
        path,
        seconds,
        bytes,
        missing: show.missing(),
        blurred: blurred.len(),
    }))
}

/// The videos in it. Those that come next are opened early, on threads of their own.
struct Films {
    open: Arc<Film>,
    longest: u32,
    reels: HashMap<u32, Reel>,
    came: Sender<()>,
}

enum Reel {
    Coming(Arc<Journey>, Receiver<Result<Clip>>),
    Running(Box<Reading>),
    /// It has no more pictures, or none that can be read. The last one stays.
    Done,
}

impl Drop for Reel {
    fn drop(&mut self) {
        if let Self::Coming(journey, _) = self {
            journey.end();
        }
    }
}

impl Films {
    /// Opens those that are needed soon, and forgets those that were. Returns what's still on
    /// its way.
    fn prepare(&mut self, show: &mut Slides, pictures: &mut Pictures) -> HashSet<u32> {
        let wanted: HashSet<u32> = show.films().iter().map(|film| film.photo).collect();
        self.reels.retain(|photo, _| wanted.contains(photo));
        let mut coming = HashSet::new();
        for photo in wanted {
            let reel = self.reels.entry(photo).or_insert_with(|| {
                let (journey, (send, opened)) = (Arc::new(Journey::default()), channel());
                let (open, on_it, came) = (self.open.clone(), journey.clone(), self.came.clone());
                thread::spawn(move || {
                    priority::loading();
                    let _ = send.send(open(photo, &on_it));
                    let _ = came.send(());
                });
                Reel::Coming(journey, opened)
            });
            let Reel::Coming(_, opened) = reel else {
                continue;
            };
            let Ok(opened) = opened.try_recv() else {
                coming.insert(photo);
                continue;
            };
            let begun = opened.and_then(|clip| {
                let size = clip.fit(self.longest);
                let screen = pictures.screen((photo, false), clip.size, size)?;
                let mut reading = Reading::new(clip, size, screen)?;
                reading.show(0.0)?;
                Ok(reading)
            });
            match begun {
                Ok(reading) => *reel = Reel::Running(Box::new(reading)),
                Err(_) => show.stand_still(photo),
            }
        }
        coming
    }

    /// Has each of them show the picture for right now.
    fn show(&mut self, show: &Slides) {
        for film in show.films().iter().filter(|film| film.plays) {
            if let Some(reel) = self.reels.get_mut(&film.photo)
                && let Reel::Running(reading) = reel
                && reading.show(film.at).is_err()
            {
                *reel = Reel::Done;
            }
        }
    }

    /// Adds what's heard of them with this picture.
    fn hear(&mut self, show: &Slides, samples: &mut [f32]) {
        for film in show.films().iter().filter(|film| film.plays) {
            if let Some(Reel::Running(reading)) = self.reels.get_mut(&film.photo) {
                reading.hear(samples, heard(film.loud));
            }
        }
    }
}

/// Whether a small version of a photo has much less detail than there's room for.
fn is_blurred(longest: u32, full: (u32, u32), room: u32) -> bool {
    let full = full.0.max(full.1);
    // Of one that's only in the cloud, nobody may know how large it is. Then the small
    // version is all that's known.
    let could = if full > longest { full.min(room) } else { room };
    longest as f64 * 1.5 < could as f64
}

/// Waits until everything is there for the next picture. Returns whether something new
/// came, or nothing at all if it's to stop.
fn wait(
    show: &mut Slides,
    (pictures, films, news): &mut (&mut Pictures, &mut Films, &Receiver<()>),
    (look, gauge): (&Look, &Gauge),
    (step, longest): (f64, u32),
    talk: &Talk,
) -> Option<bool> {
    let mut fresh = false;
    loop {
        if talk.is_stopped() {
            return None;
        }
        let coming = films.prepare(show, pictures);
        let wants = show.wants(pictures);
        pictures.want(&wants, longest);
        // Those that come later have time until then.
        let due = show.due(step);
        let missing = wants.iter().any(|&(photo, detail)| {
            let needed = detail == Detail::Thumb || due == Some(photo);
            let failed = pictures.failure(photo).is_some();
            let picture = pictures.get(photo);
            let there = picture.is_some_and(|p| p.detail >= detail || p.limited);
            needed && !failed && !there
        });
        let held_up = due.is_some_and(|photo| coming.contains(&photo));
        if !missing && !held_up {
            break;
        }
        // It comes with whatever else has been loaded by then.
        let _ = news.recv_timeout(Duration::from_millis(100));
        fresh = true;
    }
    while let Some(photo) = show.curious() {
        // Without a thumbnail, the middle has to do.
        show.know(photo, look(photo).ok().flatten());
    }
    while let Some(photo) = show.flat() {
        show.deepen(photo, gauge(photo).ok());
    }
    Some(fresh)
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod tests {
    use super::*;
    use crate::slides::{Effect, length};
    use pica_edit::{Mix, Pixels};
    use pica_library::watch::{Watch, describe, film, listen, tone};
    use std::{path::Path, sync::atomic::AtomicU32};

    const SIZE: (u32, u32) = (320, 180);

    /// How light the photos are. That says which one it is.
    fn light(photo: u32) -> u8 {
        40 + 20 * photo as u8
    }

    /// Photos as wide as the video, and so slow to load that a slideshow would have to
    /// wait. Photo 5 is broken, and of photo 6 there's only a small version.
    fn supply() -> Supply {
        let open = |photo: u32, longest: Option<u32>| {
            if longest.is_some() {
                std::thread::sleep(Duration::from_millis(30));
            }
            anyhow::ensure!(photo != 5, "broken");
            let small = longest.is_none() || photo == 6;
            let (width, height) = if small { (32, 18) } else { SIZE };
            Ok(Opened {
                pixels: Pixels::from_fn(width, height, |_, _| [light(photo); 3]),
                full: (1600, 900),
                original: !small,
                own: None,
                scene: None,
            })
        };
        Supply {
            open: Box::new(open),
            look: Box::new(|_| Ok(None)),
            gauge: Box::new(|_| bail!("nobody can tell")),
            about: Box::new(|_| Default::default()),
            film: Arc::new(|_, _| bail!("that's no video")),
            stats: Arc::default(),
        }
    }

    fn order(photos: &[u32], effect: Effect, folder: &Path) -> Order {
        let choice = Choice {
            effect,
            seconds: 2.0,
            shuffled: false,
            deep: false,
        };
        Order {
            photos: photos.to_vec(),
            choice,
            seed: 1,
            size: SIZE,
            folder: folder.to_owned(),
            name: "Show".into(),
            songs: Vec::new(),
            quiet: false,
        }
    }

    fn made(order: Order) -> Made {
        let made = make(order, supply(), &Talk::default(), &|| {});
        made.unwrap().expect("nobody stopped it")
    }

    /// How light the middle of every picture is.
    fn watch(path: &Path) -> Vec<u8> {
        let mut watch = Watch::open(path).unwrap();
        let next = || watch.picture().unwrap().map(|(_, picture)| picture);
        let pictures = std::iter::from_fn(next);
        pictures.map(|picture| picture.at(160, 90)[1]).collect()
    }

    /// Which photo it is, if it's one all by itself.
    fn photo(shade: u8) -> Option<u32> {
        (1..10).find(|photo| shade.abs_diff(light(*photo)) <= 3)
    }

    /// The photos that stay for a while. On its way to another shade, a picture can look
    /// like any of them.
    fn seen(shades: &[u8]) -> Vec<u32> {
        let runs = shades.chunk_by(|a, b| photo(*a) == photo(*b));
        let runs = runs.filter(|run| run.len() > 12);
        runs.filter_map(|run| photo(run[0])).collect()
    }

    #[test]
    fn every_photo_has_its_time() {
        let plain = [Effect::Cut, Effect::Fade, Effect::Cube, Effect::KenBurns];
        for effect in plain.into_iter().chain([Effect::Mix(Mix::Bloom)]) {
            let folder = tempfile::tempdir().unwrap();
            let made = made(order(&[1, 5, 2, 6, 3], effect, folder.path()));
            assert_eq!((made.missing, made.blurred), (1, 1), "{effect:?}");
            let shades = watch(&made.path);
            // Two seconds for each of the four, and the way out. A photo can be late by
            // a picture, but no more.
            let seconds = shades.len() as f64 / 60.0;
            assert!((seconds - made.seconds).abs() < 1e-9);
            assert!((seconds - 8.6).abs() < 0.1, "{effect:?} takes {seconds}");
            // From black to black, with one photo after the other.
            assert!(shades[0] < 5 && shades.last() < Some(&20), "{shades:?}");
            assert_eq!(seen(&shades), [1, 2, 6, 3], "{effect:?}");
            for (at, photo_of) in [(1.5, 1), (3.5, 2), (5.5, 6), (7.5, 3)] {
                let shade = shades[(at * 60.0) as usize];
                assert_eq!(photo(shade), Some(photo_of), "{effect:?} at {at}: {shade}");
            }
        }
    }

    #[test]
    fn photos_have_depth_in_it() {
        let folder = tempfile::tempdir().unwrap();
        // Something light is in front of the rest, right of the middle.
        let card = |x: u32, width: u32| (width * 5 / 8..width * 3 / 4).contains(&x);
        let open = move |_: u32, longest: Option<u32>| {
            Ok(Opened {
                pixels: Pixels::from_fn(640, 360, |x, _| [if card(x, 640) { 230 } else { 30 }; 3]),
                full: (640, 360),
                original: longest.is_some(),
                own: None,
                scene: None,
            })
        };
        let gauge = move |photo: u32| {
            anyhow::ensure!(photo == 1, "nobody can tell");
            let near = (0..64 * 36)
                .map(|at| card(at % 64, 64) as u8 as f32)
                .collect();
            Ok(Depth::new((64, 36), near).unwrap())
        };
        let supply = Supply {
            open: Box::new(open),
            gauge: Box::new(gauge),
            ..supply()
        };
        let mut order = order(&[1, 2], Effect::Fade, folder.path());
        order.choice.deep = true;
        let made = make(order, supply, &Talk::default(), &|| {});
        let mut watch = Watch::open(&made.unwrap().unwrap().path).unwrap();
        let next = || watch.picture().unwrap().map(|(_, picture)| picture);
        let begins = |picture: Pixels| (0..320).find(|x| picture.at(*x, 90)[1] > 110);
        let places: Vec<_> = std::iter::from_fn(next).map(begins).collect();
        // It goes by from the first picture on. Of the other photo, nobody knows more.
        let at = |seconds: f64| places[(seconds * 60.0) as usize].expect("it's there");
        assert!(at(0.7) > at(1.9) + 2, "{places:?}");
        assert_eq!((at(3.0), at(3.9)), (200, 200), "{places:?}");
    }

    #[test]
    fn its_music_fades_with_the_last_photo() {
        let folder = tempfile::tempdir().unwrap();
        let song = folder.path().join("song.wav");
        tone(&song, 440, 1.3, 44_100).unwrap();
        let order_with = |song: &Path| Order {
            songs: vec![song.to_owned()],
            ..order(&[1, 2, 3], Effect::Fade, folder.path())
        };
        let made = made(order_with(&song));
        assert_eq!(seen(&watch(&made.path)), [1, 2, 3]);
        let samples = listen(&made.path).unwrap();
        // For both ears, and as long as the pictures.
        let second = samples.len() as f64 / made.seconds;
        assert!((second / 96_000.0 - 1.0).abs() < 0.02, "{second}");
        let loud = |at: f64| {
            let from = (at * second) as usize;
            let some = &samples[from..from + 4800];
            some.iter().fold(0.0, |most: f32, sample| most.max(*sample))
        };
        for at in [0.2, 1.7, 3.0] {
            assert!((0.45..0.55).contains(&loud(at)), "{at}: {}", loud(at));
        }
        let fades = [4.5, 5.5, 6.0, made.seconds - 0.1].map(loud);
        assert!(fades.is_sorted_by(|a, b| *a > b + 0.02), "{fades:?}");
        assert!(fades[3] < 0.05, "{fades:?}");

        // What's wrong with the music is known before there's a file.
        let files = || std::fs::read_dir(folder.path()).unwrap().count();
        let before = files();
        let gone = order_with(&folder.path().join("gone.mp3"));
        let error = make(gone, supply(), &Talk::default(), &|| {}).unwrap_err();
        assert_eq!(error.to_string(), "“gone.mp3” isn't there any more");
        assert_eq!(files(), before);
    }

    #[test]
    fn a_small_version_is_only_a_problem_if_it_shows() {
        let is = |longest, full| is_blurred(longest, full, 1920);
        assert!(is(512, (6000, 4000)) && is(1024, (1800, 1200)));
        assert!(!is(2048, (6000, 4000)) && !is(1600, (6000, 4000)));
        // The photo isn't much larger itself, or that's not known.
        assert!(!is(512, (600, 400)) && is(512, (512, 384)));
    }

    #[test]
    fn its_length_is_known_before() {
        let choice = Choice {
            effect: Effect::Automatic,
            seconds: 2.0,
            shuffled: false,
            deep: false,
        };
        // Photos 2 and 3 are of the same moment, photo 4 is a panorama, and photo 5 is a
        // video.
        let taken = |photo: u32| match photo {
            3 => 2 * 86_400_000 + 1000,
            _ => photo as i64 * 86_400_000,
        };
        let shape = |photo: u32| if photo == 4 { 6.0 } else { 16.0 / 9.0 };
        let seconds = |photo: u32| (photo == 5).then_some(2.5);
        let photos = [1, 2, 3, 4, 5];
        let facts = photos.map(|photo| (Some(shape(photo)), Some(taken(photo)), seconds(photo)));
        let screen = SIZE.0 as f64 / SIZE.1 as f64;
        let long = length(facts, choice, screen);
        assert!(
            (long - (2.0 + 2.0 + 1.2 + 6.0 + 2.5 + 0.6)).abs() < 1e-9,
            "{long}"
        );

        let folder = tempfile::tempdir().unwrap();
        let open = move |photo: u32, longest: Option<u32>| {
            let width = (180.0 * shape(photo)) as u32;
            Ok(Opened {
                pixels: Pixels::from_fn(width, 180, |_, _| [light(photo); 3]),
                full: (width, 180),
                original: longest.is_some(),
                own: None,
                scene: None,
            })
        };
        let path = film(&folder.path().join("film.mp4"), SIZE, 2.5, None, |_| {
            [90; 3]
        })
        .unwrap();
        let supply = Supply {
            open: Box::new(open),
            about: Box::new(move |photo| Told {
                taken: Some(taken(photo)),
                seconds: seconds(photo),
                ..Told::default()
            }),
            film: Arc::new(move |_, _| Clip::open(&path, None)),
            ..supply()
        };
        let order = Order {
            choice,
            ..order(&photos, Effect::Cut, folder.path())
        };
        let made = make(order, supply, &Talk::default(), &|| {});
        let made = made.unwrap().unwrap();
        assert!((made.seconds - long).abs() < 0.1, "{made:?}");
    }

    #[test]
    fn videos_play_in_it() {
        let folder = tempfile::tempdir().unwrap();
        let song = folder.path().join("song.wav");
        tone(&song, 440, 3.0, 44_100).unwrap();
        // It gets redder, and is twice as large as it's going to be. Another one was filmed
        // upright, and has a part that's never seen.
        let red = |at: f64| [(40.0 + at * 50.0) as u8, 30, 200];
        let wide = film(
            &folder.path().join("a.mp4"),
            (640, 360),
            3.0,
            Some(&song),
            red,
        )
        .unwrap();
        let upright = film(&folder.path().join("b.mp4"), (360, 180), 9.0, None, red).unwrap();
        describe(&upright, &[], true).unwrap();
        // How they look by themselves, 60 times in a second.
        let colors = |path: &Path, (x, y): (u32, u32)| {
            let mut watch = Watch::open(path).unwrap();
            let next = || watch.picture().unwrap().map(|(_, picture)| picture);
            let pictures = std::iter::from_fn(next);
            pictures.map(|picture| picture.at(x, y)).collect::<Vec<_>>()
        };
        let (alone, turned) = (colors(&wide, (300, 100)), colors(&upright, (100, 100)));

        // Photo 8 can't be played.
        let of = move |photo: u32, _: &Journey| match photo {
            2 => {
                thread::sleep(Duration::from_millis(300));
                Clip::open(&wide, None)
            }
            4 => Clip::open(&upright, None),
            _ => bail!("no such video"),
        };
        let about = |photo: u32| Told {
            seconds: [(2, 3.0), (4, 9.0), (8, 9.0)]
                .into_iter()
                .find(|f| f.0 == photo)
                .map(|f| f.1),
            ..Told::default()
        };
        let with_films = Supply {
            about: Box::new(about),
            film: Arc::new(of),
            ..supply()
        };
        let all = order(&[1, 2, 3, 4, 8], Effect::Cut, folder.path());
        let made = make(all, with_films, &Talk::default(), &|| {})
            .unwrap()
            .unwrap();
        // Three times two seconds at most for the long one, and two for what's only a photo.
        let parts = [2.0, 3.0, 2.0, 6.0, 2.0, 0.6];
        assert!(
            (made.seconds - parts.iter().sum::<f64>()).abs() < 0.1,
            "{made:?}"
        );
        assert_eq!(made.missing, 0);
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4);
        let pictures = colors(&made.path, (160, 90));
        let at = |seconds: f64| pictures[(seconds * 60.0) as usize];
        assert!(near(at(1.0), [light(1); 3]), "{:?}", at(1.0));
        for moment in [0.1, 0.5, 1.0, 2.0, 2.9] {
            let (seen, alone) = (at(2.0 + moment), alone[(moment * 60.0) as usize]);
            assert!(near(seen, alone), "{moment}: {seen:?}, but {alone:?}");
        }
        assert!(near(at(6.0), [light(3); 3]), "{:?}", at(6.0));
        for moment in [0.5, 2.5, 3.5] {
            let (seen, alone) = (at(7.0 + moment), turned[(moment * 60.0) as usize]);
            assert!(near(seen, alone), "{moment}: {seen:?}, but {alone:?}");
        }
        assert!(near(at(14.0), [light(8); 3]), "{:?}", at(14.0));
        // Half as wide as it's high, in the middle.
        let beside = colors(&made.path, (100, 90));
        assert_eq!(beside[9 * 60], [0; 3]);
        let edge = colors(&made.path, (120, 90))[9 * 60];
        assert!(edge[2] > 150, "{edge:?}");

        // It's heard for as long as it's seen.
        let samples = listen(&made.path).unwrap();
        let length = samples.len() as f64 / 96_000.0;
        assert!((length - made.seconds).abs() < 0.05, "{length}");
        let loud = |from: f64, to: f64| {
            let [from, to] = [from, to].map(|at| (at * 48_000.0) as usize * 2);
            let samples = samples[from..to].iter();
            samples.fold(0.0, |most: f32, sample| most.max(*sample))
        };
        for (from, to) in [(0.0, 1.95), (5.1, made.seconds - 0.1)] {
            assert!(loud(from, to) < 0.02, "{from}: {}", loud(from, to));
        }
        // Nothing is missing in between.
        for part in 0..145 {
            let from = 2.03 + part as f64 * 0.02;
            let loud = loud(from, from + 0.02);
            assert!((0.4..0.6).contains(&loud), "{from}: {loud}");
        }
        // Unless nobody wants to hear them.
        let order = Order {
            quiet: true,
            ..order(&[1, 2], Effect::Cut, folder.path())
        };
        let supply = Supply {
            about: Box::new(about),
            ..supply()
        };
        let made = make(order, supply, &Talk::default(), &|| {})
            .unwrap()
            .unwrap();
        assert!(listen(&made.path).is_err());
    }

    #[test]
    fn it_can_be_stopped_and_photos_can_go() {
        let folder = tempfile::tempdir().unwrap();
        let files = || std::fs::read_dir(folder.path()).unwrap().count();
        let (talk, calls) = (Talk::default(), AtomicU32::new(0));
        let tell = || {
            assert_eq!(files(), 1);
            if calls.fetch_add(1, Ordering::Relaxed) == 20 {
                talk.stop();
            }
        };
        let order_of = |photos: &[u32]| order(photos, Effect::Cut, folder.path());
        let made = make(order_of(&[1, 2, 3]), supply(), &talk, &tell);
        assert!(made.unwrap().is_none());
        assert_eq!((files(), calls.into_inner()), (0, 21));
        assert!(talk.at().0 == 1 && (0.02..0.2).contains(&talk.at().1));

        // The one that's up goes at once, and one to come never comes.
        let talk = Talk::default();
        let tell = || {
            if talk.at().1 > 0.25 {
                talk.forget(&HashSet::from([2, 3]));
            }
        };
        let made = make(order_of(&[1, 2, 3, 4]), supply(), &talk, &tell);
        let made = made.unwrap().unwrap();
        assert_eq!(made.missing, 2);
        assert_eq!(seen(&watch(&made.path)), [1, 4]);

        // Nothing is left of a video of nothing.
        let before = files();
        let made = make(order_of(&[5, 5]), supply(), &Talk::default(), &|| {});
        assert!(made.is_err() && files() == before);
    }

    #[test]
    fn it_does_not_take_as_long_as_watching_it() {
        let folder = tempfile::tempdir().unwrap();
        let order = Order {
            size: (1920, 1080),
            ..order(&[1, 2, 3], Effect::KenBurns, folder.path())
        };
        let started = Instant::now();
        let made = made(order);
        let took = started.elapsed().as_secs_f64();
        println!("{} s in {took:.2} s", made.seconds);
        // Without a graphics card, nobody would watch it in Pica either.
        let about = Gpu::new().unwrap().adapter.get_info();
        let has_card = about.device_type != wgpu::DeviceType::Cpu;
        assert!(took < made.seconds || !has_card, "{took}");
    }
}
