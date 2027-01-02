//! Videos where the system only decodes them: when each picture is due, and how sound and
//! pictures stay together, is up to this.

use super::{About, EARLY, fit, understood};
use crate::{
    media::Picture,
    movie::Movie,
    music::named,
    priority,
    sound::{Track, Voice},
};
use anyhow::{Context, Result};
use pica_edit::elsewhere::Surface;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

#[cfg(not(target_os = "macos"))]
use crate::decoder;
#[cfg(target_os = "macos")]
use tests::decoder;

/// See [`super::Screen`].
pub type Screen = Box<dyn FnMut(Surface) -> Result<()> + Send>;

/// Pictures that are ready before it's their time. Each takes up to 24 MB.
const AHEAD: usize = 3;
/// How long the same picture stays at most while the computer is too slow for all of them.
const PATIENCE: Duration = Duration::from_millis(100);
/// Time is set to what's heard if it's this far off, in seconds, and otherwise gets closer
/// bit by bit.
const FAR: f64 = 0.06;
/// Two moments closer than this are the same.
const SAME: f64 = 1e-4;

/// Reads what a video says about itself.
pub fn about(path: &Path) -> Result<About> {
    let read = || {
        let mut movie = Movie::of(path)?;
        if movie.size.is_none() || movie.seconds.is_none() {
            let film = decoder::Film::open(path, &movie)?;
            movie.size = movie.size.or(Some(film.size()));
            movie.seconds = movie.seconds.or(film.seconds());
        }
        Ok(movie)
    };
    let movie = read().map_err(|error| named(path, error))?;
    let (size, seconds) = (movie.size.unwrap_or_default(), movie.seconds);
    Ok(understood(
        path,
        size,
        seconds.unwrap_or(0.0),
        movie.says,
        movie.made,
    ))
}

/// A picture from early in a video, no longer than this on either side.
pub(crate) fn still(path: &Path, longest: u32) -> Result<Picture> {
    let pixels = || {
        let (mut film, size, seconds) = open(path)?;
        let at = EARLY.min(seconds / 3.0);
        film.seek(at)?;
        let mut last = None;
        while let Some((time, picture)) = film.picture()? {
            last = Some(picture);
            if time >= at - 0.1 {
                break;
            }
        }
        let picture = last.context("there are no pictures in it")?;
        film.surface(picture)?.pixels(fit(size, longest))
    };
    let pixels = pixels().map_err(|error| named(path, error))?;
    Picture::from_pixels(pixels)
}

/// The pictures of a video, how large they are, and how many seconds it takes.
fn open(path: &Path) -> Result<(decoder::Film, (u32, u32), f64)> {
    let movie = Movie::of(path)?;
    let film = decoder::Film::open(path, &movie)?;
    let size = movie.size.unwrap_or(film.size());
    let seconds = movie.seconds.or(film.seconds()).unwrap_or(0.0);
    Ok((film, size, seconds))
}

/// A video that's ready to be played. Takes a while to make, on any thread.
pub struct Clip {
    film: decoder::Film,
    path: PathBuf,
    pub size: (u32, u32),
    pub seconds: f64,
    pub has_sound: bool,
    /// Where it is if it came from the cloud. Goes away once nobody reads it.
    on_the_way: Option<Arc<TempDir>>,
}

impl Clip {
    /// How large its pictures are if they're no longer than this on either side.
    pub fn fit(&self, longest: u32) -> (u32, u32) {
        fit(self.size, longest)
    }

    pub fn open(path: &Path, on_the_way: Option<Arc<TempDir>>) -> Result<Self> {
        Self::new(path, on_the_way).map_err(|error| named(path, error))
    }

    fn new(path: &Path, on_the_way: Option<Arc<TempDir>>) -> Result<Self> {
        let (film, size, seconds) = open(path)?;
        Ok(Self {
            size,
            seconds,
            has_sound: film.has_sound(),
            film,
            path: path.to_owned(),
            on_the_way,
        })
    }
}

/// A video that's read and not played: one picture after the other, as fast as somebody
/// has use for them.
pub struct Reading {
    film: decoder::Film,
    screen: Screen,
    /// The next picture, and when it comes.
    next: Option<(f64, decoder::Picture)>,
    begun: bool,
    /// What's heard in it, until its end.
    sound: Option<decoder::Sound>,
    _on_the_way: Option<Arc<TempDir>>,
}

impl Reading {
    /// What `screen` gets can be any size, and is to be shown in the one that somebody wants.
    pub fn new(clip: Clip, _: (u32, u32), screen: Screen) -> Result<Self> {
        Ok(Self {
            // Without it, there are still the pictures.
            sound: clip
                .has_sound
                .then(|| decoder::Sound::open(&clip.path).ok())
                .flatten(),
            film: clip.film,
            screen,
            next: None,
            begun: false,
            _on_the_way: clip.on_the_way,
        })
    }

    /// Shows the picture for a moment, in seconds, unless that's what was shown last. There's
    /// no way back. After its end, the last one stays.
    pub fn show(&mut self, at: f64) -> Result<()> {
        let mut due = None;
        loop {
            if self.next.is_none() {
                self.next = self.film.picture()?;
            }
            // The first one may come a bit late.
            let first = !self.begun;
            match self.next.take_if(|next| first || next.0 <= at + SAME) {
                Some((_, picture)) => due = Some(picture),
                None => break,
            }
            self.begun = true;
        }
        match due {
            Some(picture) => (self.screen)(self.film.surface(picture)?),
            None => Ok(()),
        }
    }

    /// Adds what comes next of its sound to this, left and right by turns, and as loud as
    /// that. It's up to others to read as much as belongs to each picture.
    pub fn hear(&mut self, into: &mut [f32], loud: f32) {
        let mut own = vec![0.0; into.len()];
        let Some(sound) = &mut self.sound else { return };
        let read = sound.read(&mut own);
        if !read.is_ok_and(|read| read == own.len()) {
            self.sound = None;
        }
        for (to, from) in into.iter_mut().zip(own) {
            *to += from * loud;
        }
    }
}

/// How far a video is. If it's heard, that's what counts, and otherwise it's the time.
struct Clock {
    at: f64,
    /// When it was there, unless it has a pause.
    since: Option<Instant>,
    end: f64,
    /// How often it went to another moment.
    turn: u32,
}

impl Clock {
    fn at(&self) -> f64 {
        let more = self
            .since
            .map_or(0.0, |since| since.elapsed().as_secs_f64());
        match self.end > 0.0 {
            true => (self.at + more).min(self.end),
            false => self.at + more,
        }
    }

    fn go(&mut self, on: bool) {
        self.at = self.at();
        self.since = on.then(Instant::now);
    }

    fn seek(&mut self, to: f64) {
        self.at = to;
        self.since = self.since.map(|_| Instant::now());
        self.turn += 1;
    }

    fn is_heard(&mut self, turn: u32, at: f64) {
        if turn != self.turn || self.since.is_none() {
            return;
        }
        let now = self.at();
        let off = at - now;
        self.at = now + if off.abs() > FAR { off } else { off * 0.05 };
        self.since = Some(Instant::now());
    }
}

/// What the thread that shows a video is asked to do, and what it has to say.
struct Booth {
    state: Mutex<State>,
    asked: Condvar,
    clock: Mutex<Clock>,
}

#[derive(Default)]
struct State {
    /// Look for the picture that's up now.
    look: bool,
    /// There was one.
    came: bool,
    /// Where it was asked to go, and how often. Pictures from before that don't count.
    to: f64,
    turn: u32,
    trouble: Option<String>,
    quit: bool,
}

impl Booth {
    fn show(&self, film: &mut decoder::Film, mut screen: Screen) {
        priority::loading();
        let result = self.run(film, &mut screen);
        if let Err(error) = result {
            self.state.lock().unwrap().trouble = Some(format!("{error:#}"));
        }
    }

    /// Reads pictures before it's their time, and shows one each time it's asked to.
    fn run(&self, film: &mut decoder::Film, screen: &mut Screen) -> Result<()> {
        let (mut turn, mut to) = (0, 0.0);
        // Where it reads from to get there.
        let mut from = 0.0;
        let mut ready: VecDeque<(f64, Surface)> = VecDeque::new();
        // Read, but maybe the next one is due already, too.
        let mut held: Option<decoder::Picture> = None;
        let mut held_at = 0.0;
        let (mut begun, mut ended) = (false, false);
        let mut shown = Instant::now();
        loop {
            let (look, now) = {
                let idle = |state: &mut State| {
                    let full = ended || ready.len() >= AHEAD;
                    !state.quit && !state.look && state.turn == turn && full
                };
                let state = self.state.lock().unwrap();
                let mut state = self.asked.wait_while(state, idle).unwrap();
                if state.quit {
                    return Ok(());
                }
                to = if state.turn == turn { to } else { state.to };
                (std::mem::take(&mut state.look), state.turn)
            };
            if now != turn {
                film.seek(to)?;
                from = to;
                (turn, begun, ended, held) = (now, false, false, None);
                ready.clear();
            }
            let at = self.clock.lock().unwrap().at().max(to);
            if look {
                let mut due = None;
                // The first one may come a bit late.
                while let Some(next) = ready.front()
                    && (next.0 <= at + SAME || !begun && due.is_none())
                {
                    due = ready.pop_front();
                }
                if let Some((_, picture)) = due {
                    screen(picture)?;
                    (begun, shown) = (true, Instant::now());
                    let mut state = self.state.lock().unwrap();
                    state.came |= state.turn == turn;
                }
            }
            if ended || ready.len() >= AHEAD {
                continue;
            }
            let next = film.picture()?;
            if next.is_none() && !begun && held.is_none() && ready.is_empty() && from > 0.0 {
                // There's none any more at the very end.
                from = f64::max(from - 1.0, 0.0);
                film.seek(from)?;
                continue;
            }
            ended = next.is_none();
            let is_due = next.as_ref().is_some_and(|next| next.0 <= at + SAME);
            // On the way to another moment, only the picture that's there matters. Later,
            // some of those that come too late are better than none.
            let late = begun && held_at > to && shown.elapsed() > PATIENCE;
            if let Some(last) = held.take_if(|_| !is_due || late) {
                ready.push_back((held_at, film.surface(last)?));
            }
            if let Some((time, picture)) = next {
                match is_due {
                    true => (held, held_at) = (Some(picture), time),
                    false => ready.push_back((time, film.surface(picture)?)),
                }
            }
        }
    }
}

/// A video that's being watched. Nobody waits for it: its pictures are read and shown
/// elsewhere, and so is its sound.
pub struct Playing {
    booth: Arc<Booth>,
    voice: Option<Voice>,
    size: (u32, u32),
    seconds: f64,
    has_sound: bool,
    plays: bool,
    quiet: bool,
    loud: f32,
}

impl Playing {
    /// It has a pause at first. Without `aloud`, it doesn't even touch the speakers. What
    /// `screen` gets can be any size, and is to be shown in the one that somebody wants.
    pub fn new(clip: Clip, aloud: bool, _: (u32, u32), screen: Screen) -> Result<Self> {
        let booth = Arc::new(Booth {
            state: Mutex::default(),
            asked: Condvar::new(),
            clock: Mutex::new(Clock {
                at: 0.0,
                since: None,
                end: clip.seconds,
                turn: 0,
            }),
        });
        let voice = (aloud && clip.has_sound).then(|| {
            let (path, stays) = (clip.path.clone(), clip.on_the_way.clone());
            let clock = booth.clone();
            Voice::new(
                move || decoder::Sound::open(&path),
                move || {
                    let _ = &stays;
                    decoder::speakers()
                },
                move |turn, at| clock.clock.lock().unwrap().is_heard(turn, at),
            )
        });
        let own = booth.clone();
        let (size, seconds, has_sound) = (clip.size, clip.seconds, clip.has_sound);
        thread::spawn(move || {
            // Goes last, as Windows doesn't delete what's still open.
            let _stays = clip.on_the_way;
            let mut film = clip.film;
            own.show(&mut film, screen);
        });
        Ok(Self {
            booth,
            voice,
            size,
            seconds,
            has_sound,
            plays: false,
            quiet: false,
            loud: 1.0,
        })
    }

    /// Goes on, or has a pause. At its end, it starts again from the beginning.
    pub fn play(&mut self, on: bool) {
        if on && self.is_over() {
            self.seek(0.0);
        }
        self.plays = on;
        self.booth.clock.lock().unwrap().go(on);
        if let Some(voice) = &self.voice {
            voice.play(on);
        }
    }

    pub fn is_playing(&self) -> bool {
        self.plays && !self.is_over()
    }

    /// How far it is, in seconds.
    pub fn at(&self) -> f64 {
        self.booth.clock.lock().unwrap().at()
    }

    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    /// How large its pictures really are.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn has_sound(&self) -> bool {
        self.has_sound
    }

    fn is_over(&self) -> bool {
        // The last picture is on until the very end.
        self.seconds > 0.0 && self.at() >= self.seconds - 0.001
    }

    /// Goes to another moment.
    pub fn seek(&mut self, to: f64) {
        let to = to.clamp(0.0, self.seconds.max(0.0));
        {
            // Both at once, as the other thread looks at one after the other.
            let mut state = self.booth.state.lock().unwrap();
            self.booth.clock.lock().unwrap().seek(to);
            (state.to, state.came) = (to, false);
            state.turn += 1;
        }
        self.booth.asked.notify_all();
        if let Some(voice) = &self.voice {
            voice.seek(to);
        }
    }

    pub fn mute(&mut self, on: bool) {
        self.quiet = on;
        self.tell_how_loud();
    }

    /// How loud it is next to others, from 0 to 1.
    pub fn turn(&mut self, loud: f32) {
        self.loud = loud;
        self.tell_how_loud();
    }

    fn tell_how_loud(&self) {
        if let Some(voice) = &self.voice {
            voice.turn(if self.quiet { 0.0 } else { self.loud }, 0.0);
        }
    }

    /// Why it can't go on, if it can't.
    pub fn trouble(&self) -> Option<String> {
        self.booth.state.lock().unwrap().trouble.clone()
    }

    /// Has the picture for right now shown, to be called for every frame. Returns whether
    /// there was a new one since the last time.
    pub fn look(&mut self) -> bool {
        // If somebody is at it right now, the next frame will do.
        let Ok(mut state) = self.booth.state.try_lock() else {
            return false;
        };
        state.look = true;
        self.booth.asked.notify_all();
        std::mem::take(&mut state.came)
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.booth.state.lock().unwrap().quit = true;
        self.booth.asked.notify_all();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::watch::{describe, film};
    use anyhow::{bail, ensure};
    use pica_edit::elsewhere::Colors;

    /// Instead of what the system does: files that only say how long they are. Each picture
    /// is as bright as its number says, and it has one that's complete by itself every second.
    pub mod decoder {
        use super::*;
        use crate::sound::Output;

        pub const RATE: f64 = 30.0;

        pub struct Film {
            all: u32,
            next: u32,
            /// How long it takes to read one.
            slow: Duration,
            breaks: bool,
        }

        pub type Picture = u32;

        impl Film {
            pub fn open(path: &Path, _: &Movie) -> Result<Self> {
                let about = std::fs::read_to_string(path)?;
                let mut numbers = about.split(' ').map(str::parse::<u32>);
                let mut number = || numbers.next().context("it's something else")?.context("no");
                Ok(Self {
                    all: number()?,
                    slow: Duration::from_millis(number()?.into()),
                    breaks: number()? > 0,
                    next: 0,
                })
            }

            pub fn size(&self) -> (u32, u32) {
                (160, 90)
            }

            pub fn seconds(&self) -> Option<f64> {
                Some(self.all as f64 / RATE)
            }

            pub fn has_sound(&self) -> bool {
                false
            }

            pub fn picture(&mut self) -> Result<Option<(f64, u32)>> {
                thread::sleep(self.slow);
                ensure!(!(self.breaks && self.next >= 20), "it's torn");
                let next = self.next;
                self.next += 1;
                Ok((next < self.all).then_some((next as f64 / RATE, next)))
            }

            pub fn surface(&mut self, picture: u32) -> Result<Surface> {
                let bytes = [vec![picture as u8; 4], vec![128; 2]].concat();
                Ok(Surface {
                    bytes,
                    row: 2,
                    stored: (2, 2),
                    seen: [0, 0, 2, 2],
                    deep: false,
                    turns: 0,
                    colors: Colors::default(),
                })
            }

            pub fn seek(&mut self, to: f64) -> Result<()> {
                self.next = (to.floor() * RATE) as u32;
                Ok(())
            }
        }

        pub struct Sound;

        impl Sound {
            pub fn open(_: &Path) -> Result<Self> {
                bail!("there's nothing to hear")
            }
        }

        impl Track for Sound {
            fn read(&mut self, _: &mut [f32]) -> Result<usize> {
                Ok(0)
            }

            fn seek(&mut self, _: f64) -> Result<()> {
                Ok(())
            }
        }

        impl Output for Sound {
            fn left(&mut self) -> Result<usize> {
                Ok(0)
            }

            fn write(&mut self, _: &[f32]) -> Result<()> {
                Ok(())
            }

            fn go(&mut self, _: bool) -> Result<()> {
                Ok(())
            }

            fn forget(&mut self) -> Result<()> {
                Ok(())
            }
        }

        pub fn speakers() -> Result<Sound> {
            Ok(Sound)
        }
    }

    type Seen = Arc<Mutex<Vec<(Instant, u32)>>>;

    fn screen() -> (Screen, Seen) {
        let seen = Seen::default();
        let own = seen.clone();
        let screen = move |surface: Surface| {
            let number = surface.bytes[0].into();
            own.lock().unwrap().push((Instant::now(), number));
            Ok(())
        };
        (Box::new(screen), seen)
    }

    /// A video of this many pictures, where each takes so many milliseconds to read.
    fn clip(folder: &TempDir, pictures: u32, slow: u32, breaks: bool) -> Clip {
        let path = folder.path().join("pretend.avi");
        let about = format!("{pictures} {slow} {}", breaks as u32);
        std::fs::write(&path, about).unwrap();
        Clip::open(&path, None).unwrap()
    }

    /// Looks at it as often as a screen does, until something is so.
    fn watch(playing: &mut Playing, mut done: impl FnMut(&mut Playing, bool) -> bool) {
        let since = Instant::now();
        loop {
            let came = playing.look();
            if done(playing, came) {
                return;
            }
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "it takes forever"
            );
            thread::sleep(Duration::from_millis(4));
        }
    }

    #[test]
    fn every_picture_is_shown_when_its_time_has_come() {
        let folder = tempfile::tempdir().unwrap();
        let (screen, seen) = screen();
        let mut playing =
            Playing::new(clip(&folder, 30, 2, false), true, (160, 90), screen).unwrap();
        assert_eq!((playing.seconds(), playing.size()), (1.0, (160, 90)));
        // The first one is there before it starts.
        watch(&mut playing, |_, came| came);
        assert!(!playing.is_playing() && playing.at() == 0.0);
        let started = Instant::now();
        playing.play(true);
        watch(&mut playing, |playing, _| !playing.is_playing());
        let took = started.elapsed().as_secs_f64();
        assert!((1.0..1.1).contains(&took), "{took}");
        let pictures = std::mem::take(&mut *seen.lock().unwrap());
        assert_eq!(pictures[0].1, 0);
        for (when, number) in &pictures[1..] {
            let late = (*when - started).as_secs_f64() - *number as f64 / decoder::RATE;
            assert!((-0.001..0.05).contains(&late), "{number}: {late}");
        }
        // None is missing, unless this computer had other things to do.
        assert!(pictures.len() >= 27, "{}", pictures.len());
        // From its end, it starts again.
        playing.play(true);
        watch(&mut playing, |_, came| came);
        assert!(playing.is_playing() && seen.lock().unwrap()[0].1 < 3);
    }

    #[test]
    fn another_moment_has_the_picture_that_belongs_there() {
        let folder = tempfile::tempdir().unwrap();
        let (screen, seen) = screen();
        let mut playing =
            Playing::new(clip(&folder, 150, 1, false), false, (160, 90), screen).unwrap();
        watch(&mut playing, |_, came| came);
        // Also back, and to the very end.
        for (to, want) in [(3.9, 117), (1.02, 30), (1.0, 30), (5.0, 149), (0.0, 0)] {
            playing.seek(to);
            watch(&mut playing, |_, came| came);
            assert_eq!(seen.lock().unwrap().last().unwrap().1, want, "{to}");
            assert!((playing.at() - to).abs() < 1e-9);
        }
        // Nothing else was shown on the way, and nothing comes in a pause.
        assert_eq!(seen.lock().unwrap().len(), 6);
        // On the way, it goes somewhere else.
        playing.seek(4.9);
        playing.seek(2.5);
        watch(&mut playing, |_, came| came);
        assert_eq!(seen.lock().unwrap().last().unwrap().1, 75);
        playing.play(true);
        watch(&mut playing, |playing, _| playing.at() > 2.8);
        playing.play(false);
        let at = playing.at();
        thread::sleep(Duration::from_millis(60));
        assert_eq!(playing.at(), at);
    }

    #[test]
    fn a_slow_computer_shows_some_of_them() {
        let folder = tempfile::tempdir().unwrap();
        let (screen, seen) = screen();
        // Half as fast as they come.
        let mut playing =
            Playing::new(clip(&folder, 60, 66, false), false, (160, 90), screen).unwrap();
        watch(&mut playing, |_, came| came);
        playing.play(true);
        watch(&mut playing, |playing, _| !playing.is_playing());
        let pictures = seen.lock().unwrap().len();
        assert!((8..40).contains(&pictures), "{pictures}");
    }

    #[test]
    fn what_cant_go_on_says_why() {
        let folder = tempfile::tempdir().unwrap();
        let (screen, _) = screen();
        let mut playing =
            Playing::new(clip(&folder, 60, 0, true), false, (160, 90), screen).unwrap();
        playing.play(true);
        watch(&mut playing, |playing, _| playing.trouble().is_some());
        assert_eq!(playing.trouble().unwrap(), "it's torn");
    }

    #[test]
    fn one_picture_after_the_other_is_read_as_fast_as_somebody_wants() {
        let folder = tempfile::tempdir().unwrap();
        let (screen, seen) = screen();
        let mut reading = Reading::new(clip(&folder, 30, 0, false), (160, 90), screen).unwrap();
        // Twice as often as there are others.
        for at in 0..70 {
            reading.show(at as f64 / 60.0).unwrap();
        }
        let numbers: Vec<u32> = seen.lock().unwrap().iter().map(|seen| seen.1).collect();
        assert_eq!(numbers, (0..30).collect::<Vec<_>>());
        let still = still(&folder.path().join("pretend.avi"), 100).unwrap();
        assert_eq!(still.size(), (100, 56));
    }

    #[test]
    fn what_is_heard_sets_the_time() {
        let mut clock = Clock {
            at: 0.0,
            since: None,
            end: 10.0,
            turn: 0,
        };
        clock.is_heard(0, 5.0);
        assert_eq!(clock.at(), 0.0);
        clock.go(true);
        // It took a while until something was heard.
        thread::sleep(Duration::from_millis(100));
        clock.is_heard(0, 0.01);
        assert!((clock.at() - 0.01).abs() < 0.005, "{}", clock.at());
        // A bit off is no reason to jump.
        let now = clock.at();
        clock.is_heard(0, now + 0.04);
        assert!(clock.at() < now + 0.02);
        // What was heard before it went elsewhere doesn't count.
        clock.seek(7.0);
        clock.is_heard(0, 0.1);
        assert!(clock.at() >= 7.0);
        clock.go(false);
        clock.seek(12.0);
        assert_eq!(clock.at(), 10.0);
    }

    #[test]
    fn files_say_the_same_here_as_to_macos() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("IMG_1.mov");
        film(&path, (320, 180), 1.5, None, |_| [90; 3]).unwrap();
        let says = [
            (
                "com.apple.quicktime.creationdate",
                "2024-05-01T21:34:56+0900",
            ),
            (
                "com.apple.quicktime.location.ISO6709",
                "+35.6586+139.7454+024.000/",
            ),
            ("com.apple.quicktime.model", "iPhone 15 Pro"),
            ("com.apple.quicktime.content.identifier", "0A1B-2C3D"),
        ];
        describe(&path, &says, true).unwrap();
        let plain = folder.path().join("a.mp4");
        film(&plain, (64, 64), 0.5, None, |_| [90; 3]).unwrap();
        for path in [path, plain] {
            let (here, there) = (about(&path).unwrap(), super::super::about(&path).unwrap());
            assert_eq!(here.pairing, there.pairing);
            let (here, there) = (here.details, there.details);
            assert_eq!((here.width, here.height), (there.width, there.height));
            let seconds = here.seconds.unwrap() - there.seconds.unwrap();
            assert!(seconds.abs() < 0.01, "{seconds}");
            assert_eq!((here.taken, here.zone), (there.taken, there.zone));
            assert_eq!(here.camera, there.camera);
            assert_eq!(
                (here.latitude, here.longitude),
                (there.latitude, there.longitude)
            );
        }
    }
}
