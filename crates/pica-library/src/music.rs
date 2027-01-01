//! Music for slideshows: songs of the user's own, one after the other, and then the first
//! again. They are played, or written into a video.

use crate::video::{careful, known, table};
use anyhow::{Context, Result, anyhow, bail, ensure};
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_av_foundation::*;
use objc2_avf_audio::*;
use objc2_core_audio_types::kAudioFormatLinearPCM;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::{
    fs,
    path::{Path, PathBuf},
    ptr::NonNull,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread,
    time::Duration,
};

/// Samples in a second, for each ear.
pub const SAMPLES: u32 = 48_000;
/// How long music takes to go, in seconds, when a slideshow is stopped or has a pause.
const FADE: f64 = 0.5;
/// How often to see whether a song is over.
const LOOK: Duration = Duration::from_millis(50);

pub(crate) fn url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

/// Why a song or a video can't be used, with its name.
pub(crate) fn named(path: &Path, error: anyhow::Error) -> anyhow::Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match path.exists() {
        true => anyhow!("“{name}” can't be played: {error:#}"),
        false => anyhow!("“{name}” isn't there any more"),
    }
}

/// Sound as it's read from songs, and how it goes into a video before it's compressed:
/// left and right by turns.
fn plain() -> Result<Retained<NSDictionary<NSString, objc2::runtime::AnyObject>>> {
    // SAFETY: these are constants set up by the framework.
    unsafe {
        let yes = NSNumber::new_bool(true);
        let no = NSNumber::new_bool(false);
        Ok(table(&[
            (
                known(AVFormatIDKey)?,
                &NSNumber::new_u32(kAudioFormatLinearPCM),
            ),
            (known(AVSampleRateKey)?, &NSNumber::new_f64(SAMPLES.into())),
            (known(AVNumberOfChannelsKey)?, &NSNumber::new_u32(2)),
            (known(AVLinearPCMBitDepthKey)?, &NSNumber::new_u32(32)),
            (known(AVLinearPCMIsFloatKey)?, &yes),
            (known(AVLinearPCMIsBigEndianKey)?, &no),
            (known(AVLinearPCMIsNonInterleaved)?, &no),
        ]))
    }
}

/// A song that's being read.
pub(crate) struct Song {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
}

impl Song {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        // SAFETY: the file is only read.
        let asset = || careful(|| unsafe { AVURLAsset::URLAssetWithURL_options(&url(path), None) });
        let open = || Self::of(&*asset()?);
        autoreleasepool(|_| open()).map_err(|error| named(path, error))
    }

    /// What's heard in something that's open already.
    pub(crate) fn of(asset: &AVURLAsset) -> Result<Self> {
        let sound = plain()?;
        // SAFETY: it's only read, and the table has the right types.
        careful(|| unsafe {
            ensure!(!asset.hasProtectedContent(), "it's protected from copying");
            #[allow(deprecated, reason = "nobody waits for it on this thread")]
            let tracks = asset.tracksWithMediaType(known(AVMediaTypeAudio)?);
            let track = tracks.firstObject().context("there's no sound in it")?;
            let output = AVAssetReaderTrackOutput::initWithTrack_outputSettings(
                AVAssetReaderTrackOutput::alloc(),
                &track,
                Some(&sound),
            );
            let reader = AVAssetReader::initWithAsset_error(AVAssetReader::alloc(), asset)
                .map_err(|error| anyhow!("{}", error.localizedDescription()))?;
            ensure!(
                reader.canAddOutput(&output),
                "macOS doesn't know its format"
            );
            reader.addOutput(&output);
            ensure!(reader.startReading(), "it can't be read");
            anyhow::Ok(Self { reader, output })
        })?
    }

    /// Adds some samples. Returns when the first of them comes, in seconds, or nothing if
    /// there were none left.
    pub(crate) fn read(&self, samples: &mut Vec<f32>) -> Result<Option<f64>> {
        autoreleasepool(|_| {
            // SAFETY: the sound that comes is ours, and it's copied to where there's room.
            unsafe {
                let Some(sound) = careful(|| self.output.copyNextSampleBuffer())? else {
                    return match self.reader.error() {
                        Some(error) => Err(anyhow!("{}", error.localizedDescription())),
                        None => Ok(None),
                    };
                };
                let time = sound.presentation_time_stamp();
                let at = time.value as f64 / time.timescale.max(1) as f64;
                let Some(data) = sound.data_buffer() else {
                    return Ok(Some(at));
                };
                let (start, more) = (samples.len(), data.data_length() / size_of::<f32>());
                samples.resize(start + more, 0.0);
                if more > 0 {
                    let to = NonNull::from(&mut samples[start]).cast();
                    let copied = data.copy_data_bytes(0, more * size_of::<f32>(), to);
                    ensure!(copied == 0, "it can't be read");
                }
                Ok(Some(at))
            }
        })
    }
}

/// A song that's read bit by bit.
pub(crate) struct Tape {
    song: Song,
    begun: bool,
    /// What has been read but not been used yet.
    rest: Vec<f32>,
    used: usize,
}

impl Tape {
    pub(crate) fn new(song: Song) -> Self {
        Self {
            song,
            begun: false,
            rest: Vec::new(),
            used: 0,
        }
    }

    /// Fills this with what's next, left and right by turns. Returns how much there was. It's
    /// less only at the end.
    pub(crate) fn read(&mut self, into: &mut [f32]) -> Result<usize> {
        let mut filled = 0;
        while filled < into.len() {
            let there = &self.rest[self.used..];
            if there.is_empty() {
                (self.used, _) = (0, self.rest.clear());
                let Some(at) = self.song.read(&mut self.rest)? else {
                    break;
                };
                if !std::mem::replace(&mut self.begun, true) && at > 0.0 {
                    // In a video, it may begin a bit later than the pictures.
                    let quiet = 2 * (at * SAMPLES as f64).round() as usize;
                    self.rest.splice(..0, std::iter::repeat_n(0.0, quiet));
                }
                continue;
            }
            let some = there.len().min(into.len() - filled);
            into[filled..filled + some].copy_from_slice(&there[..some]);
            filled += some;
            self.used += some;
        }
        Ok(filled)
    }
}

/// Reads songs, one after the other.
pub struct Songs {
    files: Vec<PathBuf>,
    /// The one that's being read.
    at: usize,
    song: Tape,
}

impl Songs {
    /// Fails if one of them can't be played.
    pub fn open(files: &[PathBuf]) -> Result<Self> {
        for file in files.iter().skip(1) {
            Song::open(file)?;
        }
        let first = files.first().context("there are no songs")?;
        Ok(Self {
            files: files.to_vec(),
            at: 0,
            song: Tape::new(Song::open(first)?),
        })
    }

    /// Fills this with what's next, left and right by turns.
    pub fn read(&mut self, into: &mut [f32]) -> Result<()> {
        let mut filled = 0;
        let mut ended = 0;
        loop {
            let file = &self.files[self.at];
            let more = self.song.read(&mut into[filled..]);
            let more = more.map_err(|error| named(file, error))?;
            filled += more;
            if filled == into.len() {
                return Ok(());
            }
            ended = if more > 0 { 1 } else { ended + 1 };
            // Once around without a sound.
            if ended > self.files.len() {
                bail!("there's nothing to hear in the music");
            }
            self.at = (self.at + 1) % self.files.len();
            self.song = Tape::new(Song::open(&self.files[self.at])?);
        }
    }
}

/// Finds songs in what the user chose, and what's wrong with the first that isn't one.
/// Those in a folder come by name. It can have other files, too, such as covers.
pub fn find(chosen: &[PathBuf]) -> (Vec<PathBuf>, Option<anyhow::Error>) {
    let (mut songs, mut wrong) = (Vec::new(), None);
    for path in chosen {
        let found = match path.is_dir() {
            true => songs_in(path),
            false => Song::open(path).map(|_| vec![path.clone()]),
        };
        match found {
            Ok(found) => songs.extend(found),
            Err(error) => wrong = wrong.or(Some(error)),
        }
    }
    (songs, wrong)
}

fn songs_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let files = fs::read_dir(folder)?.filter_map(|file| Some(file.ok()?.path()));
    let mut songs: Vec<PathBuf> = files
        .filter(|file| file.is_file() && Song::open(file).is_ok())
        .collect();
    songs.sort();
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    ensure!(!songs.is_empty(), "There's no music in “{name}”");
    Ok(songs)
}

/// Plays songs on a thread of its own, so that nobody waits for a disk. They fade away
/// when it's dropped.
pub struct Player {
    tell: Sender<bool>,
}

impl Player {
    /// Starts with the first. `trouble` is called from that thread if there's a song that
    /// can't be played, and the others go on. `loud` is from 0 to 1.
    pub fn start(
        files: Vec<PathBuf>,
        loud: f32,
        trouble: impl Fn(anyhow::Error) + Send + 'static,
    ) -> Self {
        Self::with(speaker, files, loud, trouble)
    }

    fn with<S: Speaker>(
        open: impl Fn(&Path) -> Result<S> + Send + 'static,
        files: Vec<PathBuf>,
        loud: f32,
        trouble: impl Fn(anyhow::Error) + Send + 'static,
    ) -> Self {
        let (tell, told) = channel();
        thread::spawn(move || play(open, files, loud, &told, trouble));
        Self { tell }
    }

    /// Goes on, or has a pause.
    pub fn play(&self, on: bool) {
        let _ = self.tell.send(on);
    }
}

/// A song that can be heard.
trait Speaker {
    /// Goes on from where it was.
    fn play(&self) -> bool;
    fn pause(&self);
    /// Not any more once it's over.
    fn is_playing(&self) -> bool;
    /// Takes some seconds for that.
    fn turn(&self, loud: f32, seconds: f64);
}

impl Speaker for Retained<AVAudioPlayer> {
    fn play(&self) -> bool {
        // SAFETY: only one thread has it. The same goes for all of these.
        unsafe { AVAudioPlayer::play(self) }
    }

    fn pause(&self) {
        unsafe { AVAudioPlayer::pause(self) }
    }

    fn is_playing(&self) -> bool {
        unsafe { self.isPlaying() }
    }

    fn turn(&self, loud: f32, seconds: f64) {
        unsafe { self.setVolume_fadeDuration(loud, seconds) }
    }
}

fn speaker(path: &Path) -> Result<Retained<AVAudioPlayer>> {
    autoreleasepool(|_| {
        // SAFETY: the file is only read.
        let player = careful(|| unsafe {
            AVAudioPlayer::initWithContentsOfURL_error(AVAudioPlayer::alloc(), &url(path))
        })?;
        player.map_err(|error| anyhow!("{}", error.localizedDescription()))
    })
    .map_err(|error| named(path, error))
}

fn play<S: Speaker>(
    open: impl Fn(&Path) -> Result<S>,
    mut files: Vec<PathBuf>,
    loud: f32,
    told: &Receiver<bool>,
    trouble: impl Fn(anyhow::Error),
) {
    let (mut at, mut on) = (0, true);
    while !files.is_empty() {
        at %= files.len();
        let song = match open(&files[at]) {
            Ok(song) => song,
            Err(error) => {
                trouble(error);
                files.remove(at);
                continue;
            }
        };
        let hush = || {
            song.turn(0.0, FADE);
            thread::sleep(Duration::from_secs_f64(FADE));
            song.pause();
        };
        song.turn(loud, 0.0);
        let mut plays = on && song.play();
        loop {
            match told.recv_timeout(LOOK) {
                Ok(now) => on = now,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    if plays {
                        hush();
                    }
                    return;
                }
            }
            if on && !plays {
                plays = song.play();
                song.turn(loud, FADE);
            } else if !on && plays {
                hush();
                plays = false;
            } else if plays && !song.is_playing() {
                break;
            }
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };

    /// Writes down what it's told instead of making a sound. A song takes 0.3 seconds.
    struct Pretend {
        name: String,
        heard: Arc<Mutex<Vec<String>>>,
        since: Mutex<Option<Instant>>,
    }

    impl Pretend {
        fn write(&self, what: &str) {
            let line = format!("{} {what}", self.name);
            self.heard.lock().unwrap().push(line);
        }
    }

    impl Speaker for Pretend {
        fn play(&self) -> bool {
            self.write("plays");
            *self.since.lock().unwrap() = Some(Instant::now());
            true
        }

        fn pause(&self) {
            self.write("has a pause");
        }

        fn is_playing(&self) -> bool {
            let since = self.since.lock().unwrap();
            since.is_some_and(|since| since.elapsed() < Duration::from_millis(300))
        }

        fn turn(&self, loud: f32, seconds: f64) {
            if seconds > 0.0 {
                self.write(&format!("goes to {loud}"));
            }
        }
    }

    #[test]
    fn songs_follow_each_other_and_have_a_pause_when_asked() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let wrong = Arc::new(Mutex::new(Vec::new()));
        let (told, problems) = (heard.clone(), wrong.clone());
        let open = move |path: &Path| {
            let name = path.to_string_lossy().into_owned();
            ensure!(name != "b", "b is broken");
            Ok(Pretend {
                name,
                heard: told.clone(),
                since: Mutex::new(None),
            })
        };
        let trouble = move |error: anyhow::Error| problems.lock().unwrap().push(error.to_string());
        let files = ["a", "b", "c"].map(PathBuf::from).to_vec();
        let player = Player::with(open, files, 0.8, trouble);
        let until = |count: usize| {
            let started = Instant::now();
            while heard.lock().unwrap().len() < count {
                assert!(started.elapsed() < Duration::from_secs(10), "{heard:?}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        // Around, without the one that's broken.
        until(3);
        player.play(false);
        until(5);
        // Nothing happens in a pause.
        thread::sleep(Duration::from_millis(500));
        assert_eq!(heard.lock().unwrap().len(), 5);
        player.play(true);
        until(7);
        drop(player);
        until(9);
        let lines = [
            "a plays",
            "c plays",
            "a plays",
            "a goes to 0",
            "a has a pause",
            "a plays",
            "a goes to 0.8",
            "a goes to 0",
            "a has a pause",
        ];
        assert_eq!(*heard.lock().unwrap(), lines);
        assert_eq!(*wrong.lock().unwrap(), ["b is broken"]);
    }
}
