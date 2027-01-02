//! Sound where the system doesn't do all of it: brings it into one form, and has it heard on
//! a thread of its own. Everywhere here, left and right come by turns.

use crate::music::SAMPLES;
use anyhow::Result;
use std::{
    f64::consts::PI,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

/// How far what's written is ahead of what's heard, in samples for each ear. Changes of how
/// loud it is take that long.
const AHEAD: usize = SAMPLES as usize / 12;
/// How often it gets more.
const OFTEN: Duration = Duration::from_millis(10);
/// How long to wait before looking for other speakers, if those there were are gone.
const AGAIN: Duration = Duration::from_secs(1);
/// As fast as something can become louder without a click, in seconds.
const SMOOTH: f64 = 0.005;

/// Makes two channels of any number. What comes from behind and from the middle is heard on
/// both sides.
pub fn both_ears(samples: &[f32], channels: usize) -> Vec<f32> {
    let sides = samples.chunks_exact(channels.max(1));
    match channels {
        0 | 1 => samples.iter().flat_map(|&one| [one, one]).collect(),
        2 => samples.to_vec(),
        // Front, middle, one for what's very low, and back.
        6.. => sides
            .flat_map(|all| {
                let (middle, scale) = (0.707 * all[2], 1.0 / (1.0 + 2.0 * 0.707));
                let side = |at: usize| (all[at] + middle + 0.707 * all[4 + at]) * scale;
                [side(0), side(1)]
            })
            .collect(),
        _ => sides.flat_map(|all| [all[0], all[1]]).collect(),
    }
}

/// How many samples on each side make one, and how good that has to be.
const REACH: usize = 24;

/// Makes as many samples in a second as there should be.
pub struct Resampler {
    /// How many there are in a second, and how many there should be, in the smallest numbers
    /// that have the same ratio.
    from: u64,
    to: u64,
    /// How much each sample around a new one counts, for every place between two of them.
    weights: Vec<[f32; 2 * REACH]>,
    /// What's still needed of what came so far.
    rest: Vec<f32>,
    /// Where the next one is, from the first of those, in parts of `to`.
    next: u64,
}

impl Resampler {
    pub fn new(rate: u32) -> Self {
        let common = |mut a: u32, mut b: u32| {
            while b > 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let shared = common(rate.max(1), SAMPLES);
        let (from, to) = (rate.max(1) / shared, SAMPLES / shared);
        // Without what would be too high for the new ones.
        let most = (to as f64 / from as f64).min(1.0) * 0.95;
        let weights = (0..if from == to { 0 } else { to }).map(|place| {
            let place = place as f64 / to as f64;
            let weight = |at: usize| {
                let x = at as f64 - (REACH as f64 - 1.0) - place;
                let wave = match x.abs() < 1e-9 {
                    true => most,
                    false => (PI * x * most).sin() / (PI * x),
                };
                let edge = (x / REACH as f64).abs().min(1.0);
                wave * (0.42 + 0.5 * (PI * edge).cos() + 0.08 * (2.0 * PI * edge).cos())
            };
            let all: [f64; 2 * REACH] = std::array::from_fn(weight);
            let sum: f64 = all.iter().sum();
            all.map(|weight| (weight / sum) as f32)
        });
        Self {
            from: from.into(),
            to: to.into(),
            weights: weights.collect(),
            // The first one has nothing before it.
            rest: vec![0.0; 2 * (REACH - 1)],
            next: 0,
        }
    }

    /// Adds what can be made with these, and keeps the rest.
    pub fn push(&mut self, samples: &[f32], into: &mut Vec<f32>) {
        if self.weights.is_empty() {
            return into.extend_from_slice(samples);
        }
        self.rest.extend_from_slice(samples);
        let there = self.rest.as_chunks::<2>().0;
        loop {
            let at = (self.next / self.to) as usize;
            let Some(around) = there.get(at..at + 2 * REACH) else {
                break;
            };
            let weights = &self.weights[(self.next % self.to) as usize];
            let mut both = [0.0; 2];
            for (sample, weight) in around.iter().zip(weights) {
                both[0] += sample[0] * weight;
                both[1] += sample[1] * weight;
            }
            into.extend(both);
            self.next += self.from;
        }
        let used = ((self.next / self.to) as usize).min(there.len());
        self.rest.drain(..2 * used);
        self.next -= used as u64 * self.to;
    }

    /// Adds the very last ones.
    pub fn end(&mut self, into: &mut Vec<f32>) {
        if !self.weights.is_empty() {
            self.push(&[0.0; 2 * REACH], into);
        }
    }
}

/// Something to hear.
pub trait Track {
    /// Fills this with what's next. Returns how much there was, which is less only at the end.
    fn read(&mut self, into: &mut [f32]) -> Result<usize>;
    /// Goes to another moment, in seconds.
    fn seek(&mut self, to: f64) -> Result<()>;
}

/// What makes the sound.
pub trait Output {
    /// How much of what was written isn't heard yet, in samples for each ear.
    fn left(&mut self) -> Result<usize>;
    fn write(&mut self, samples: &[f32]) -> Result<()>;
    /// Starts, or has a pause.
    fn go(&mut self, on: bool) -> Result<()>;
    /// Forgets what isn't heard yet, in a pause.
    fn forget(&mut self) -> Result<()>;
}

/// What somebody wants to hear.
#[derive(Clone, Copy)]
struct Wants {
    plays: bool,
    /// Where it should be, and how often that was said.
    from: f64,
    turn: u32,
    loud: f32,
    /// How long it takes until it's that loud, in seconds.
    fade: f64,
    over: bool,
    quit: bool,
}

/// Something that's heard. Nobody ever waits for it.
pub struct Voice {
    told: Arc<(Mutex<Wants>, Condvar)>,
}

impl Voice {
    /// It has a pause at first. `heard` is told how far it is, with the number of times that
    /// it went to another moment. If there's nothing that makes a sound, it's over at once.
    pub fn new<T: Track, O: Output>(
        open: impl FnOnce() -> Result<T> + Send + 'static,
        output: impl Fn() -> Result<O> + Send + 'static,
        heard: impl Fn(u32, f64) + Send + 'static,
    ) -> Self {
        let wants = Wants {
            plays: false,
            from: 0.0,
            turn: 0,
            loud: 1.0,
            fade: 0.0,
            over: false,
            quit: false,
        };
        let told = Arc::new((Mutex::new(wants), Condvar::new()));
        let own = told.clone();
        thread::spawn(move || {
            let mut tries = 0;
            let mut from = (0, 0.0);
            let result = open().and_then(|mut track| {
                loop {
                    let result = output().and_then(|mut output| {
                        speak(&own, &mut track, &mut output, &heard, &mut from, &mut tries)
                    });
                    tries += 1;
                    // Most likely, somebody unplugged their headphones.
                    if result.is_ok() || tries > 2 {
                        return result;
                    }
                    thread::sleep(AGAIN / 4 * tries);
                }
            });
            // Whatever it was, it's quiet now.
            let _ = result;
            own.0.lock().unwrap().over = true;
        });
        Self { told }
    }

    fn tell(&self, change: impl FnOnce(&mut Wants)) {
        change(&mut self.told.0.lock().unwrap());
        self.told.1.notify_all();
    }

    pub fn play(&self, on: bool) {
        self.tell(|wants| wants.plays = on);
    }

    pub fn seek(&self, to: f64) {
        self.tell(|wants| (wants.from, wants.turn, wants.over) = (to, wants.turn + 1, false));
    }

    pub fn turn(&self, loud: f32, seconds: f64) {
        self.tell(|wants| (wants.loud, wants.fade) = (loud, seconds));
    }

    pub fn is_over(&self) -> bool {
        self.told.0.lock().unwrap().over
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.tell(|wants| wants.quit = true);
    }
}

/// Goes on until nobody wants to hear it any more, or until something goes wrong. Then,
/// `from` says where that was, and after how many jumps.
fn speak(
    told: &(Mutex<Wants>, Condvar),
    track: &mut impl Track,
    output: &mut impl Output,
    heard: &impl Fn(u32, f64),
    (turn, from): &mut (u32, f64),
    tries: &mut u32,
) -> Result<()> {
    let (wants, changed) = told;
    if *from > 0.0 {
        track.seek(*from)?;
    }
    let start = *from;
    let (mut start, mut written, mut ended, mut on) = (start, 0u64, false, false);
    let (mut loud, mut goal) = (wants.lock().unwrap().loud, None);
    let mut step = 0.0;
    let mut samples = vec![0.0; AHEAD / 4 * 2];
    loop {
        let now = {
            let idle = |wants: &mut Wants| {
                let silent = !wants.plays || wants.over;
                !wants.quit && wants.turn == *turn && silent && !on
            };
            *changed.wait_while(wants.lock().unwrap(), idle).unwrap()
        };
        if now.quit {
            return output.go(false);
        }
        if now.turn != *turn {
            if std::mem::take(&mut on) {
                output.go(false)?;
            }
            output.forget()?;
            (*turn, start, written, ended) = (now.turn, now.from, 0, false);
            track.seek(start)?;
            *from = start;
            continue;
        }
        if !now.plays {
            on = false;
            output.go(false)?;
            continue;
        }
        if goal != Some(now.loud) {
            // What's heard is a bit behind.
            let samples = (now.fade * 0.8).max(SMOOTH) * SAMPLES as f64;
            // At the start, there's nothing to fade from.
            loud = if written == 0 { now.loud } else { loud };
            step = ((now.loud - loud).abs() as f64 / samples) as f32;
            goal = Some(now.loud);
        }
        let mut left = output.left()?;
        if on {
            *from = start + written.saturating_sub(left as u64) as f64 / SAMPLES as f64;
            heard(*turn, *from);
            *tries = 0;
        }
        while left < AHEAD && !ended {
            let read = track.read(&mut samples)?;
            ended = read < samples.len();
            let samples = &mut samples[..read];
            for both in samples.as_chunks_mut::<2>().0 {
                loud += (now.loud - loud).clamp(-step, step);
                *both = both.map(|sample| sample * loud);
            }
            output.write(samples)?;
            left += read / 2;
            written += read as u64 / 2;
        }
        if !on {
            output.go(true)?;
            on = true;
        }
        if ended && left == 0 {
            on = false;
            output.go(false)?;
            let mut wants = wants.lock().unwrap();
            wants.over |= wants.turn == *turn;
            continue;
        }
        let wants = wants.lock().unwrap();
        let _ = changed.wait_timeout(wants, OFTEN).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::{f64::consts::TAU, time::Instant};

    fn wave(rate: u32, hertz: f64, seconds: f64) -> Vec<f32> {
        let samples = 0..(rate as f64 * seconds) as u32;
        let sound = |at: u32| (at as f64 / rate as f64 * hertz * TAU).sin() as f32 * 0.5;
        samples.flat_map(|at| [sound(at), -sound(at)]).collect()
    }

    #[test]
    fn any_rate_becomes_the_same_sound() {
        for rate in [8000, 11_025, 22_050, 44_100, 48_000, 96_000] {
            let (mut resampler, mut all) = (Resampler::new(rate), Vec::new());
            // In pieces, as they come.
            for piece in wave(rate, 400.0, 0.5).chunks(2 * 777) {
                resampler.push(piece, &mut all);
            }
            resampler.end(&mut all);
            let want = wave(SAMPLES, 400.0, 0.5);
            let missing = all.len().abs_diff(want.len());
            assert!(missing <= 2 * 8, "{rate}: {missing}");
            let middle = want.len() / 4..want.len() * 3 / 4;
            for (got, want) in all[middle.clone()].iter().zip(&want[middle]) {
                assert!((got - want).abs() < 0.002, "{rate}: {got} isn't {want}");
            }
        }
        // What's too high to be heard with fewer samples isn't there, rather than wrong.
        let (mut resampler, mut all) = (Resampler::new(96_000), Vec::new());
        resampler.push(&wave(96_000, 40_000.0, 0.2), &mut all);
        assert!(all[2000..].iter().all(|sample| sample.abs() < 0.003));
    }

    #[test]
    fn all_channels_are_heard() {
        assert_eq!(both_ears(&[0.1, 0.2], 1), [0.1, 0.1, 0.2, 0.2]);
        assert_eq!(both_ears(&[0.1, 0.2], 2), [0.1, 0.2]);
        // Somebody speaks in the middle, and something is behind on the left.
        let all = both_ears(&[0.0, 0.0, 0.5, 0.0, 0.5, 0.0], 6);
        assert!(all[0] > all[1] && all[1] > 0.1 && all[0] < 0.5, "{all:?}");
    }

    /// Counts up, so that each sample says where it's from.
    struct Counting {
        at: usize,
        all: usize,
    }

    impl Track for Counting {
        fn read(&mut self, into: &mut [f32]) -> Result<usize> {
            let some = (2 * (self.all - self.at)).min(into.len());
            for both in into[..some].as_chunks_mut::<2>().0 {
                *both = [self.at as f32; 2];
                self.at += 1;
            }
            Ok(some)
        }

        fn seek(&mut self, to: f64) -> Result<()> {
            self.at = (to * SAMPLES as f64).round() as usize;
            Ok(())
        }
    }

    #[derive(Default)]
    struct Room {
        /// What has been written, and how much of it has been heard.
        written: Vec<f32>,
        heard: usize,
        since: Option<Instant>,
        breaks: bool,
        opened: usize,
    }

    impl Room {
        fn listen(&mut self) {
            if let Some(since) = self.since {
                let more = since.elapsed().as_secs_f64() * SAMPLES as f64;
                self.heard = (self.heard + more as usize).min(self.written.len() / 2);
                self.since = Some(Instant::now());
            }
        }
    }

    /// Takes as long as real ones.
    struct Pretend(Arc<Mutex<Room>>);

    impl Output for Pretend {
        fn left(&mut self) -> Result<usize> {
            let mut room = self.0.lock().unwrap();
            if std::mem::take(&mut room.breaks) {
                bail!("somebody unplugged it");
            }
            room.listen();
            Ok(room.written.len() / 2 - room.heard)
        }

        fn write(&mut self, samples: &[f32]) -> Result<()> {
            self.0.lock().unwrap().written.extend(samples);
            Ok(())
        }

        fn go(&mut self, on: bool) -> Result<()> {
            let mut room = self.0.lock().unwrap();
            room.listen();
            room.since = on.then(Instant::now);
            Ok(())
        }

        fn forget(&mut self) -> Result<()> {
            let mut room = self.0.lock().unwrap();
            let heard = 2 * room.heard;
            room.written.truncate(heard);
            Ok(())
        }
    }

    type Said = Arc<Mutex<Vec<(u32, f64)>>>;

    fn voice(seconds: f64) -> (Voice, Arc<Mutex<Room>>, Said) {
        let (room, said) = (Arc::new(Mutex::new(Room::default())), Said::default());
        let all = (seconds * SAMPLES as f64) as usize;
        let (own, tells) = (room.clone(), said.clone());
        let output = move || {
            let mut room = own.lock().unwrap();
            room.opened += 1;
            (room.since, room.heard) = (None, room.written.len() / 2);
            Ok(Pretend(own.clone()))
        };
        let heard = move |turn, at| tells.lock().unwrap().push((turn, at));
        let voice = Voice::new(move || Ok(Counting { at: 0, all }), output, heard);
        (voice, room, said)
    }

    fn until(what: &str, mut is_so: impl FnMut() -> bool) {
        let since = Instant::now();
        while !is_so() {
            assert!(since.elapsed() < Duration::from_secs(10), "no {what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_voice_is_heard_from_any_moment_until_its_end() {
        let (voice, room, said) = voice(0.4);
        let heard = || room.lock().unwrap().heard;
        thread::sleep(Duration::from_millis(50));
        assert_eq!(heard(), 0);
        voice.play(true);
        until("sound", || heard() > 4000);
        voice.play(false);
        until("pause", || room.lock().unwrap().since.is_none());
        let so_far = heard();
        // It goes on with the next sample.
        voice.play(true);
        until("sound", || heard() > so_far + 2000);
        voice.seek(0.3);
        until("end", || voice.is_over());
        let room = room.lock().unwrap();
        let all: Vec<f32> = room.written.iter().step_by(2).copied().collect();
        let jump = all.windows(2).position(|two| two[1] != two[0] + 1.0);
        let jump = jump.unwrap();
        assert!(jump >= so_far + 2000, "{jump}");
        assert_eq!(all[jump + 1], 14_400.0);
        assert_eq!(all.last(), Some(&(0.4 * SAMPLES as f32 - 1.0)));
        // What it says is never ahead of what was heard.
        let said = said.lock().unwrap();
        assert!(said.iter().any(|&(turn, at)| turn == 0 && at > 0.05));
        let (turn, at) = *said.last().unwrap();
        assert!(turn == 1 && at > 0.3 && at <= 0.4, "{turn} {at}");
    }

    #[test]
    fn a_voice_gets_quiet_and_goes_on_elsewhere() {
        let (voice, room, _) = voice(5.0);
        voice.seek(1.0);
        voice.play(true);
        let count = || room.lock().unwrap().written.len() / 2;
        until("sound", || count() > 3000);
        room.lock().unwrap().breaks = true;
        until("other speakers", || room.lock().unwrap().opened == 2);
        let before = count();
        until("sound there", || count() > before + 2000);
        // It repeats what wasn't heard before, if anything.
        let at = room.lock().unwrap().written[2 * before];
        let last = room.lock().unwrap().written[2 * before - 1];
        assert!(at <= last + 1.0 && at >= SAMPLES as f32, "{at} {last}");
        voice.turn(0.0, 0.1);
        until("quiet", || {
            room.lock().unwrap().written.last() == Some(&0.0)
        });
        // Not at once.
        let room = room.lock().unwrap();
        let ones = room.written.iter().step_by(2).rev();
        let fading = ones.skip_while(|&&one| one == 0.0);
        let low = fading
            .take_while(|&&one| one < SAMPLES as f32 * 0.9)
            .count();
        assert!(low > 2000, "{low}");
    }

    #[test]
    fn without_anything_that_makes_a_sound_its_over() {
        let none = || -> Result<Pretend> { bail!("there are no speakers") };
        let voice = Voice::new(|| Ok(Counting { at: 0, all: 9 }), none, |_, _| {});
        voice.play(true);
        until("end", || voice.is_over());
    }
}
