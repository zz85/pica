//! macOS reads songs, and plays them.

use super::{SAMPLES, Speaker, named};
use crate::video::{careful, known, table};
use anyhow::{Context, Result, anyhow, ensure};
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_av_foundation::*;
use objc2_avf_audio::*;
use objc2_core_audio_types::kAudioFormatLinearPCM;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::{path::Path, ptr::NonNull};

pub(crate) fn url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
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
pub struct Song {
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

pub fn speaker(path: &Path) -> Result<Retained<AVAudioPlayer>> {
    autoreleasepool(|_| {
        // SAFETY: the file is only read.
        let player = careful(|| unsafe {
            AVAudioPlayer::initWithContentsOfURL_error(AVAudioPlayer::alloc(), &url(path))
        })?;
        player.map_err(|error| anyhow!("{}", error.localizedDescription()))
    })
    .map_err(|error| named(path, error))
}
