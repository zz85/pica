//! Videos that the user has: what they say about themselves, still pictures of them, and
//! playing them. Those that Pica makes are in [`crate::video`].

use crate::{
    dates,
    media::{self, Details, Picture},
    music::{Song, Tape, named, url},
    priority,
    video::{careful, known, table},
};
use anyhow::{Context, Result, anyhow, ensure};
use objc2::{
    AnyThread, MainThreadMarker,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_av_foundation::*;
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGSize};
use objc2_core_media::{CMTime, CMTimeFlags};
use objc2_core_video::*;
use objc2_foundation::{NSDate, NSDictionary, NSNumber, NSString};
use objc2_quartz_core::CACurrentMediaTime;
use pica_edit::Surface;
use std::{
    path::Path,
    ptr,
    sync::{Arc, Condvar, Mutex},
    thread,
};
use tempfile::TempDir;

/// Where the picture that stands for a video is from, in seconds. By then, it has begun,
/// and the camera has come to rest.
const EARLY: f64 = 1.0;
/// Parts of a second that times are counted in. All common numbers of pictures fit.
const PARTS: i32 = 60_000;

fn time(seconds: f64) -> CMTime {
    CMTime {
        value: (seconds * PARTS as f64).round() as i64,
        timescale: PARTS,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

/// In seconds, if it's known.
fn seconds(time: CMTime) -> Option<f64> {
    let known = time.flags.contains(CMTimeFlags::Valid) && time.timescale > 0;
    let endless = CMTimeFlags::ImpliedValueFlagsMask;
    let known = known && !time.flags.intersects(endless);
    known.then(|| time.value as f64 / time.timescale as f64)
}

/// What a video says about itself.
pub struct About {
    pub details: Details,
    /// What the moving part of a Live Photo has in common with the photo.
    pub pairing: Option<String>,
}

struct Source {
    asset: Retained<AVURLAsset>,
    track: Retained<AVAssetTrack>,
    /// How its pictures have to be turned.
    turn: CGAffineTransform,
    /// When they're upright.
    size: (u32, u32),
    seconds: f64,
}

impl Source {
    fn open(path: &Path) -> Result<Self> {
        let open = || {
            // macOS only says "no", so find out why while we still can.
            std::fs::File::open(path)?;
            // SAFETY: the file is only read.
            careful(|| unsafe {
                let asset = AVURLAsset::URLAssetWithURL_options(&url(path), None);
                #[allow(deprecated, reason = "nobody waits for it on this thread")]
                let tracks = asset.tracksWithMediaType(known(AVMediaTypeVideo)?);
                let track = tracks
                    .firstObject()
                    .context("there are no pictures in it")?;
                let (turn, size) = (track.preferredTransform(), track.naturalSize());
                let across = |a: f64, b: f64| (a * size.width + b * size.height).abs();
                let size = (across(turn.a, turn.c), across(turn.b, turn.d));
                ensure!(size.0 >= 1.0 && size.1 >= 1.0, "its pictures have no size");
                Ok(Self {
                    turn,
                    size: (size.0.round() as u32, size.1.round() as u32),
                    seconds: seconds(asset.duration()).unwrap_or(0.0),
                    asset,
                    track,
                })
            })?
        };
        autoreleasepool(|_| open()).map_err(|error| named(path, error))
    }
}

/// Reads what a video says about itself.
pub fn about(path: &Path) -> Result<About> {
    let source = Source::open(path)?;
    autoreleasepool(|_| {
        let mut details = Details {
            width: source.size.0,
            height: source.size.1,
            seconds: Some(source.seconds),
            ..Details::default()
        };
        let (mut pairing, mut make, mut model) = (None, None, None);
        // SAFETY: only reads it.
        let (all, made) = careful(|| unsafe {
            let made = source.asset.creationDate();
            (
                source.asset.metadata(),
                made.and_then(|made| made.dateValue()),
            )
        })?;
        for item in all {
            // SAFETY: as above.
            let (name, text) = unsafe { (item.identifier(), item.stringValue()) };
            let Some((name, text)) = name.zip(text) else {
                continue;
            };
            let text = text.to_string().trim().to_owned();
            if text.is_empty() {
                continue;
            }
            // Those of QuickTime, and what phones with Android write instead.
            match &*name.to_string() {
                "mdta/com.apple.quicktime.creationdate" => {
                    if let Some((taken, zone)) = dates::from_iso(&text) {
                        (details.taken, details.zone) = (Some(taken), zone);
                    }
                }
                "mdta/com.apple.quicktime.location.ISO6709" | "udta/%A9xyz" => {
                    if let Some((latitude, longitude)) = pica_cloud::iso_6709(&text) {
                        (details.latitude, details.longitude) = (Some(latitude), Some(longitude));
                    }
                }
                "mdta/com.apple.quicktime.make" | "udta/%A9mak" => make = Some(text),
                "mdta/com.apple.quicktime.model" | "udta/%A9mod" | "mdta/com.android.model" => {
                    model = Some(text);
                }
                "mdta/com.apple.quicktime.content.identifier" => pairing = Some(text),
                _ => {}
            }
        }
        details.camera = media::camera(make, model);
        if details.taken.is_none() {
            // That's in the world's time, or what the camera takes for it, so the name of
            // the file is better.
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let made = made.filter(|_| dates::from_name(&name).is_none());
            details.taken = made.and_then(|made| local(&made));
        }
        Ok(About { details, pairing })
    })
}

/// A moment as the clock here showed it. Cameras without a clock say 1904 or 1970.
fn local(date: &NSDate) -> Option<i64> {
    let millis = (date.timeIntervalSince1970() * 1000.0) as i64;
    let year = 365 * 86_400_000;
    (millis > year).then(|| dates::local(millis)).flatten()
}

/// A picture from early in a video, no longer than this on either side.
pub(crate) fn still(path: &Path, longest: u32) -> Result<Picture> {
    let source = Source::open(path)?;
    let at = EARLY.min(source.seconds / 3.0);
    autoreleasepool(|_| {
        // SAFETY: the video is only read, and nobody wants to know which one it became.
        let picture = careful(|| unsafe {
            let asset = &source.asset;
            let maker = AVAssetImageGenerator::initWithAsset(AVAssetImageGenerator::alloc(), asset);
            maker.setAppliesPreferredTrackTransform(true);
            maker.setMaximumSize(CGSize::new(longest.into(), longest.into()));
            // Otherwise it's the next one that's complete by itself, which can be the first.
            maker.setRequestedTimeToleranceBefore(time(0.1));
            maker.setRequestedTimeToleranceAfter(time(0.5));
            #[allow(deprecated, reason = "nobody waits for it on this thread")]
            maker.copyCGImageAtTime_actualTime_error(time(at), ptr::null_mut())
        })?;
        let picture = picture.map_err(|error| anyhow!("{}", error.localizedDescription()));
        let picture = picture.map_err(|error| named(path, error))?;
        Ok(CFRetained::from(picture).into())
    })
}

/// A video that's ready to be played. Takes a while to make, on any thread.
pub struct Clip {
    asset: Retained<AVURLAsset>,
    /// For those whose pictures aren't upright.
    upright: Option<Retained<AVVideoComposition>>,
    pub size: (u32, u32),
    pub seconds: f64,
    pub has_sound: bool,
    /// Where it is if it came from the cloud. Goes away with this.
    _on_the_way: Option<Arc<TempDir>>,
}

// SAFETY: both can be used on any thread, and nobody changes them any more.
unsafe impl Send for Clip {}

impl Clip {
    /// How large its pictures are if they're no longer than this on either side.
    pub fn fit(&self, longest: u32) -> (u32, u32) {
        let (width, height) = self.size;
        let scale = (longest as f64 / width.max(height) as f64).min(1.0);
        // Half of a color can't be stored.
        let even = |side: u32| ((side as f64 * scale / 2.0).round() as u32 * 2).max(2);
        (even(width), even(height))
    }

    pub fn open(path: &Path, on_the_way: Option<Arc<TempDir>>) -> Result<Self> {
        let source = Source::open(path)?;
        autoreleasepool(|_| {
            let CGAffineTransform { a, b, c, d, .. } = source.turn;
            // SAFETY: the video is only read.
            careful(|| unsafe {
                let asset = &source.asset;
                ensure!(source.track.isPlayable(), "macOS can't play it");
                #[allow(deprecated, reason = "nobody waits for it on this thread")]
                let sound = asset.tracksWithMediaType(known(AVMediaTypeAudio)?);
                #[allow(deprecated, reason = "nobody waits for it on this thread")]
                let upright = ((a, b, c, d) != (1.0, 0.0, 0.0, 1.0))
                    .then(|| AVVideoComposition::videoCompositionWithPropertiesOfAsset(asset));
                Ok(Self {
                    upright,
                    size: source.size,
                    seconds: source.seconds,
                    has_sound: !sound.is_empty(),
                    asset: source.asset.clone(),
                    _on_the_way: on_the_way,
                })
            })?
        })
        .map_err(|error| named(path, error))
    }
}

/// Gets each picture of a video as it comes. They're in Display P3, like all pictures
/// here.
pub type Screen = Box<dyn FnMut(Surface) -> Result<()> + Send>;

/// Keeps a picture from being replaced by a later one.
struct Hold(#[expect(dead_code, reason = "it only has to be there")] Retained<CVPixelBuffer>);

// SAFETY: it can be let go of on any thread, and that's all that happens to it.
unsafe impl Send for Hold {}
unsafe impl Sync for Hold {}

/// What the thread that shows a video is asked to do, and what it has to say.
#[derive(Default)]
struct Booth {
    state: Mutex<State>,
    asked: Condvar,
}

#[derive(Default)]
struct State {
    /// Look for the picture that's up now.
    look: bool,
    /// There was one.
    came: bool,
    /// How often it went to another moment. Pictures from before that don't count.
    turn: u32,
    trouble: Option<String>,
    quit: bool,
}

/// Where a video's pictures come from.
struct Output(Retained<AVPlayerItemVideoOutput>);

// SAFETY: it's made to be asked from the thread that draws, whichever that is, and only
// one does.
unsafe impl Send for Output {}

/// What the pictures of a video have to be like to be shown.
fn shown_as(size: (u32, u32)) -> Result<Retained<NSDictionary<NSString, AnyObject>>> {
    // SAFETY: everything in the tables has the type that it's documented to have.
    unsafe {
        let colors = table(&[
            (
                known(AVVideoColorPrimariesKey)?,
                known(AVVideoColorPrimaries_P3_D65)?,
            ),
            (
                known(AVVideoTransferFunctionKey)?,
                known(AVVideoTransferFunction_IEC_sRGB)?,
            ),
            (
                known(AVVideoYCbCrMatrixKey)?,
                known(AVVideoYCbCrMatrix_ITU_R_709_2)?,
            ),
        ]);
        let key = |name: &objc2_core_foundation::CFString| NSString::from_str(&name.to_string());
        let number = NSNumber::new_u32;
        Ok(table(&[
            (
                &key(kCVPixelBufferPixelFormatTypeKey),
                &number(kCVPixelFormatType_32BGRA),
            ),
            (&key(kCVPixelBufferWidthKey), &number(size.0)),
            (&key(kCVPixelBufferHeightKey), &number(size.1)),
            (
                &key(kCVPixelBufferIOSurfacePropertiesKey),
                &NSDictionary::<NSString, NSString>::new(),
            ),
            (known(AVVideoColorPropertiesKey)?, &colors),
        ]))
    }
}

/// A picture, for those who draw it.
fn surface(picture: Retained<CVPixelBuffer>) -> Option<Surface> {
    Some(Surface {
        memory: CVPixelBufferGetIOSurface(Some(&picture))?,
        owner: Box::new(Hold(picture)),
    })
}

/// A video that's read and not played: one picture after the other, as fast as somebody
/// has use for them.
pub struct Reading {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderVideoCompositionOutput>,
    screen: Screen,
    /// The next picture, and when it comes.
    next: Option<(f64, Retained<CVPixelBuffer>)>,
    begun: bool,
    /// What's heard in it, until its end.
    sound: Option<Tape>,
    _clip: Clip,
}

impl Reading {
    /// `size` is that of the pictures which `screen` gets, and comes from [`Clip::fit`].
    pub fn new(clip: Clip, size: (u32, u32), screen: Screen) -> Result<Self> {
        autoreleasepool(|_| {
            let settings = shown_as(size)?;
            // Without it, there are still the pictures.
            let sound = clip.has_sound.then(|| Song::of(&clip.asset).ok());
            // SAFETY: the video is only read.
            careful(|| unsafe {
                let asset = &clip.asset;
                let reader = AVAssetReader::initWithAsset_error(AVAssetReader::alloc(), asset)
                    .map_err(|error| anyhow!("{}", error.localizedDescription()))?;
                #[allow(deprecated, reason = "nobody waits for it on this thread")]
                let tracks = asset.tracksWithMediaType(known(AVMediaTypeVideo)?);
                let output = AVAssetReaderVideoCompositionOutput::initWithVideoTracks_videoSettings(
                    AVAssetReaderVideoCompositionOutput::alloc(),
                    &tracks,
                    Some(&settings),
                );
                #[allow(deprecated, reason = "nobody waits for it on this thread")]
                let upright = AVVideoComposition::videoCompositionWithPropertiesOfAsset(asset);
                output.setVideoComposition(Some(&upright));
                output.setAlwaysCopiesSampleData(false);
                ensure!(reader.canAddOutput(&output), "macOS can't read it");
                reader.addOutput(&output);
                ensure!(reader.startReading(), "macOS can't read it");
                Ok(Self {
                    reader,
                    output,
                    screen,
                    next: None,
                    begun: false,
                    sound: sound.flatten().map(Tape::new),
                    _clip: clip,
                })
            })?
        })
    }

    /// Shows the picture for a moment, in seconds, unless that's what was shown last. There's
    /// no way back. After its end, the last one stays.
    pub fn show(&mut self, at: f64) -> Result<()> {
        let mut due = None;
        loop {
            if self.next.is_none() {
                self.next = autoreleasepool(|_| self.read())?;
            }
            // The first one may come a bit late.
            let first = !self.begun;
            match self.next.take_if(|next| first || next.0 <= at + 1e-4) {
                Some((_, picture)) => due = Some(picture),
                None => break,
            }
            self.begun = true;
        }
        match due.and_then(surface) {
            Some(picture) => (self.screen)(picture),
            None => Ok(()),
        }
    }

    /// Adds what comes next of its sound to this, left and right by turns, and as loud as
    /// that. It's up to others to read as much as belongs to each picture.
    pub fn hear(&mut self, into: &mut [f32], loud: f32) {
        let mut own = vec![0.0; into.len()];
        let Some(tape) = &mut self.sound else { return };
        let read = tape.read(&mut own);
        if !read.is_ok_and(|read| read == own.len()) {
            self.sound = None;
        }
        for (to, from) in into.iter_mut().zip(own) {
            *to += from * loud;
        }
    }

    fn read(&mut self) -> Result<Option<(f64, Retained<CVPixelBuffer>)>> {
        // SAFETY: what comes back is ours, and nobody writes to it.
        unsafe {
            if self.reader.status() != AVAssetReaderStatus::Reading {
                return Ok(None);
            }
            let Some(sample) = careful(|| self.output.copyNextSampleBuffer())? else {
                return match self.reader.error() {
                    Some(error) => Err(anyhow!("{}", error.localizedDescription())),
                    None => Ok(None),
                };
            };
            let at = seconds(sample.presentation_time_stamp()).unwrap_or(0.0);
            let picture = sample.image_buffer().context("there's no picture")?;
            Ok(Some((at, picture.into())))
        }
    }
}

impl Output {
    /// The picture for right now, unless it was handed over already. Takes a few
    /// milliseconds if it's large, because its colors are only converted now.
    fn picture(&self) -> Option<Surface> {
        // SAFETY: as above.
        let picture = unsafe {
            let now = self.0.itemTimeForHostTime(CACurrentMediaTime());
            let new = self.0.hasNewPixelBufferForItemTime(now);
            let copy = || {
                self.0
                    .copyPixelBufferForItemTime_itemTimeForDisplay(now, ptr::null_mut())
            };
            new.then(copy)??
        };
        surface(picture)
    }
}

impl Booth {
    /// Shows one picture each time it's asked to.
    fn show(&self, output: Output, mut screen: Screen) {
        priority::loading();
        loop {
            let turn = {
                let state = self.state.lock().unwrap();
                let idle = |state: &mut State| !state.look && !state.quit;
                let mut state = self.asked.wait_while(state, idle).unwrap();
                if state.quit {
                    return;
                }
                state.look = false;
                state.turn
            };
            let shown = autoreleasepool(|_| output.picture().map(&mut screen));
            let mut state = self.state.lock().unwrap();
            match shown {
                Some(Ok(())) => state.came |= state.turn == turn,
                Some(Err(error)) => state.trouble = Some(format!("{error:#}")),
                None => {}
            }
        }
    }
}

/// A video that's being watched. It belongs to the main thread, which never waits for it:
/// its pictures are read, converted and shown elsewhere.
pub struct Playing {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    booth: Arc<Booth>,
    clip: Clip,
    plays: bool,
    /// Its sound has to be taken out before it can start.
    hush: bool,
}

impl Playing {
    /// It has a pause at first. Without `aloud`, it doesn't even touch the speakers. `size`
    /// is that of the pictures which `screen` gets, and comes from [`Clip::fit`].
    pub fn new(clip: Clip, aloud: bool, size: (u32, u32), screen: Screen) -> Result<Self> {
        let main = MainThreadMarker::new().context("videos play on the main thread")?;
        autoreleasepool(|_| {
            let settings = shown_as(size)?;
            // SAFETY: the video is only read.
            careful(|| unsafe {
                let output = AVPlayerItemVideoOutput::initWithOutputSettings(
                    AVPlayerItemVideoOutput::alloc(),
                    Some(&settings),
                );
                let item = AVPlayerItem::playerItemWithAsset(&clip.asset, main);
                item.setVideoComposition(clip.upright.as_deref());
                item.addOutput(&output);
                let player = AVPlayer::playerWithPlayerItem(Some(&item), main);
                // It's the picture that goes to the screen, not a layer of its own.
                player.setPreventsDisplaySleepDuringVideoPlayback(false);
                player.setMuted(!aloud);
                let booth = Arc::new(Booth::default());
                let (own, output) = (booth.clone(), Output(output));
                thread::spawn(move || own.show(output, screen));
                anyhow::Ok(Self {
                    player,
                    item,
                    booth,
                    hush: !aloud && clip.has_sound,
                    clip,
                    plays: false,
                })
            })?
        })
    }

    /// Goes on, or has a pause. At its end, it starts again from the beginning.
    pub fn play(&mut self, on: bool) {
        if on && self.is_over() {
            self.seek(0.0);
        }
        self.plays = on;
        // SAFETY: this is the main thread. That goes for all of these.
        unsafe {
            match on && !self.hush {
                true => self.player.play(),
                false => self.player.pause(),
            }
        }
    }

    pub fn is_playing(&self) -> bool {
        self.plays && !self.is_over()
    }

    /// How far it is, in seconds.
    pub fn at(&self) -> f64 {
        let at = seconds(unsafe { self.player.currentTime() });
        at.unwrap_or(0.0).clamp(0.0, self.seconds())
    }

    pub fn seconds(&self) -> f64 {
        self.clip.seconds
    }

    /// How large its pictures really are.
    pub fn size(&self) -> (u32, u32) {
        self.clip.size
    }

    pub fn has_sound(&self) -> bool {
        self.clip.has_sound
    }

    fn is_over(&self) -> bool {
        // The last picture is on until the very end.
        self.seconds() > 0.0 && self.at() >= self.seconds() - 0.001
    }

    /// Goes to another moment.
    pub fn seek(&mut self, to: f64) {
        let to = time(to.clamp(0.0, self.seconds()));
        {
            let mut state = self.booth.state.lock().unwrap();
            state.turn += 1;
            state.came = false;
        }
        // What's close is faster to get, but these are on a disk here.
        unsafe {
            let exactly = time(0.0);
            self.item.cancelPendingSeeks();
            self.player
                .seekToTime_toleranceBefore_toleranceAfter(to, exactly, exactly);
        }
    }

    pub fn mute(&mut self, on: bool) {
        unsafe { self.player.setMuted(on) }
    }

    /// How loud it is next to others, from 0 to 1.
    pub fn turn(&mut self, loud: f32) {
        unsafe { self.player.setVolume(loud) }
    }

    /// Why it can't go on, if it can't.
    pub fn trouble(&self) -> Option<String> {
        let trouble = self.booth.state.lock().unwrap().trouble.clone();
        if trouble.is_some() {
            return trouble;
        }
        unsafe {
            let failed = self.item.status() == AVPlayerItemStatus::Failed;
            let error = failed.then(|| self.item.error())?;
            Some(error.map_or("macOS can't play it".into(), |error| {
                error.localizedDescription().to_string()
            }))
        }
    }

    /// Takes the sound out as soon as that's possible, and starts then.
    fn take_sound_out(&mut self) {
        unsafe {
            if !self.hush || self.item.status() != AVPlayerItemStatus::ReadyToPlay {
                return;
            }
            for track in self.item.tracks() {
                let own = track.assetTrack();
                let sound = own.is_some_and(|own| Some(&*own.mediaType()) == AVMediaTypeAudio);
                track.setEnabled(!sound);
            }
        }
        self.hush = false;
        self.play(self.plays);
    }

    /// Has the picture for right now shown, to be called for every frame. Returns whether
    /// there was a new one since the last time.
    pub fn look(&mut self) -> bool {
        self.take_sound_out();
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
        // SAFETY: as above.
        unsafe { self.player.pause() }
        self.booth.state.lock().unwrap().quit = true;
        self.booth.asked.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::{describe, film};

    #[test]
    fn a_video_says_when_and_where_it_was_filmed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("IMG_1.mov");
        let red_later = |at: f64| if at < 0.5 { [0; 3] } else { [200, 30, 30] };
        film(&path, (320, 180), 2.0, None, red_later).unwrap();
        let says = [
            (
                "com.apple.quicktime.creationdate",
                "2024-05-01T21:34:56+0900",
            ),
            (
                "com.apple.quicktime.location.ISO6709",
                "+35.6586+139.7454+024.000/",
            ),
            ("com.apple.quicktime.make", "Apple"),
            ("com.apple.quicktime.model", "iPhone 15 Pro"),
            ("com.apple.quicktime.content.identifier", "0A1B-2C3D"),
        ];
        describe(&path, &says, true).unwrap();
        let About { details, pairing } = about(&path).unwrap();
        // It was filmed upright, so that's how it's shown.
        assert_eq!((details.width, details.height), (180, 320));
        assert!((details.seconds.unwrap() - 2.0).abs() < 0.02);
        let taken = dates::from_name("2024-05-01 21.34.56");
        assert_eq!((details.taken, details.zone), (taken, Some(540)));
        assert_eq!(
            details.latitude.zip(details.longitude),
            Some((35.6586, 139.7454))
        );
        assert_eq!(details.camera.as_deref(), Some("iPhone 15 Pro"));
        assert_eq!(pairing.as_deref(), Some("0A1B-2C3D"));

        // Not its first picture, which is black.
        let opened = media::open(&path, 160).unwrap();
        assert_eq!((opened.pixels.width, opened.pixels.height), (90, 160));
        assert_eq!(opened.full, (180, 320));
        let [r, g, b] = opened.pixels.at(40, 80);
        assert!(r > 150 && g < 80 && b < 80, "{r} {g} {b}");
        let reading = media::read(&path).unwrap();
        let thumb = media::open_thumb(&reading.thumb.unwrap()).unwrap();
        assert_eq!((thumb.width, thumb.height), (180, 320));
    }

    #[test]
    fn a_video_without_a_date_has_that_of_its_file() {
        let folder = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let path = folder.path().join(name);
            film(&path, (64, 64), 0.1, None, |_| [90; 3]).unwrap()
        };
        // It was just made, and says so.
        let taken = about(&make("a.mp4")).unwrap().details.taken.unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
        assert!((dates::local(now).unwrap() - taken).abs() < 60_000);
        // What the name says is when it was there, and not in the world's time.
        let named = make("VID_20240501_213456.mp4");
        assert_eq!(about(&named).unwrap().details.taken, None);
    }

    #[test]
    fn what_cant_be_played_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.mov");
        std::fs::write(&path, "once upon a time").unwrap();
        for error in [
            about(&path).err().unwrap(),
            Clip::open(&path, None).err().unwrap(),
            media::open(&path, 100).err().unwrap(),
        ] {
            assert!(
                error.to_string().contains("“notes.mov” can't be played"),
                "{error}"
            );
        }
    }
}
