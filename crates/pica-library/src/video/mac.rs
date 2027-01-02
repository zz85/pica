//! macOS writes videos, and compresses them with the part of the chip that's made for it.

use super::{ANYWHERE, RATE, SOUND_QUALITY};
use crate::music;
use anyhow::{Context, Result, anyhow, ensure};
use objc2::{
    AnyThread, exception,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_av_foundation::*;
use objc2_avf_audio::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use std::{
    panic::AssertUnwindSafe,
    path::Path,
    ptr::{self, NonNull},
    slice,
};

/// How good they look, from 0 to 1. Photos keep their detail, and what stands still
/// takes next to no room.
const QUALITY: f64 = 0.7;
/// How far sound has to be ahead of the pictures, in seconds. Otherwise, macOS waits for it
/// and takes no more of them.
pub const AHEAD: f64 = 1.0;

pub struct Writer {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    sound: Option<Sound>,
}

pub type Picture = CFRetained<CVPixelBuffer>;

/// Where its sound goes.
struct Sound {
    input: Retained<AVAssetWriterInput>,
    format: CFRetained<CMAudioFormatDescription>,
}

impl Sound {
    /// `comes_with_them` if it only comes with the pictures, and not before.
    fn new(comes_with_them: bool) -> Result<Self> {
        let size = 2 * size_of::<f32>() as u32;
        let plain = AudioStreamBasicDescription {
            mSampleRate: music::SAMPLES.into(),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: size,
            mFramesPerPacket: 1,
            mBytesPerFrame: size,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        // SAFETY: the description is copied, and what comes back is ours. Everything in
        // the table has the type that it's documented to have.
        unsafe {
            let mut format = ptr::null();
            CMAudioFormatDescriptionCreate(
                None,
                NonNull::from(&plain),
                0,
                ptr::null(),
                0,
                ptr::null(),
                None,
                NonNull::from(&mut format),
            );
            let format = NonNull::new(format.cast_mut()).context("no such sound")?;
            let settings = table(&[
                (
                    known(AVFormatIDKey)?,
                    &NSNumber::new_u32(kAudioFormatMPEG4AAC),
                ),
                (
                    known(AVSampleRateKey)?,
                    &NSNumber::new_f64(music::SAMPLES.into()),
                ),
                (known(AVNumberOfChannelsKey)?, &NSNumber::new_u32(2)),
                (
                    known(AVEncoderBitRateKey)?,
                    &NSNumber::new_u32(SOUND_QUALITY),
                ),
            ]);
            let input = careful(|| {
                let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                    AVMediaTypeAudio.context("this macOS can't make videos")?,
                    Some(&settings),
                );
                // Otherwise pictures have to wait until there's sound for a second more. Nobody
                // knows yet what's going to be heard by then, so they'd wait forever.
                input.setExpectsMediaDataInRealTime(comes_with_them);
                anyhow::Ok(input)
            })??;
            Ok(Self {
                input,
                format: CFRetained::from_raw(format),
            })
        }
    }

    /// Samples that come next, as macOS wants them.
    fn packed(&self, samples: &[f32], from: u64) -> Result<CFRetained<CMSampleBuffer>> {
        let bytes = size_of_val(samples);
        let time = CMTime {
            value: from as i64,
            timescale: music::SAMPLES as i32,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        };
        // SAFETY: there's room for that many bytes, which are copied. What comes back is
        // ours.
        unsafe {
            let mut block = ptr::null_mut();
            CMBlockBuffer::create_with_memory_block(
                None,
                ptr::null_mut(),
                bytes,
                None,
                ptr::null(),
                0,
                bytes,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            );
            let block = NonNull::new(block).context("no room for music")?;
            let block = CFRetained::from_raw(block);
            let copied =
                CMBlockBuffer::replace_data_bytes(NonNull::from(samples).cast(), &block, 0, bytes);
            ensure!(copied == 0, "no room for music");
            let mut sound = ptr::null_mut();
            CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                None,
                &block,
                &self.format,
                samples.len() as isize / 2,
                time,
                ptr::null(),
                NonNull::from(&mut sound),
            );
            let sound = NonNull::new(sound).context("no room for music")?;
            Ok(CFRetained::from_raw(sound))
        }
    }
}

/// One of the names that Apple's frameworks have for things.
pub(crate) fn known(name: Option<&'static NSString>) -> Result<&'static NSString> {
    name.context("this macOS can't make videos")
}

pub(crate) fn table(
    pairs: &[(&NSString, &AnyObject)],
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let (names, values): (Vec<_>, Vec<_>) = pairs.iter().copied().unzip();
    NSDictionary::from_slices(&names, &values)
}

/// Apple's frameworks throw when they're used in the wrong way, which would end Pica.
pub(crate) fn careful<T>(what: impl FnOnce() -> T) -> Result<T> {
    exception::catch(AssertUnwindSafe(what)).map_err(|thrown| match thrown {
        Some(thrown) => anyhow!("{thrown:?}"),
        None => anyhow!("macOS can't do that"),
    })
}

impl Writer {
    /// Starts one. Until then, there may be somebody else's file there, so nothing is removed
    /// if that fails. `sound` if there is some, and whether it only comes with the pictures.
    pub fn create(path: &Path, size: (u32, u32), sound: Option<bool>) -> Result<Self> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let sound = sound.map(Sound::new).transpose()?;
        // SAFETY: everything in these tables has the type that it's documented to have.
        let (writer, input, adaptor) = careful(|| unsafe {
            let writer = AVAssetWriter::initWithURL_fileType_error(
                AVAssetWriter::alloc(),
                &url,
                AVFileTypeMPEG4.context("this macOS can't make videos")?,
            )
            .map_err(|error| anyhow!("{}", error.localizedDescription()))?;
            let settings = Self::settings(size)?;
            let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                AVMediaTypeVideo.context("this macOS can't make videos")?,
                Some(&settings),
            );
            input.setExpectsMediaDataInRealTime(false);
            input.setMediaTimeScale(RATE as i32);
            let number = |n: u32| NSNumber::new_u32(n);
            let key = |key: &'static CFString| <CFString as AsRef<NSString>>::as_ref(key);
            let given = table(&[
                (
                    key(kCVPixelBufferPixelFormatTypeKey),
                    &number(kCVPixelFormatType_32BGRA),
                ),
                (key(kCVPixelBufferWidthKey), &number(size.0)),
                (key(kCVPixelBufferHeightKey), &number(size.1)),
            ]);
            let adaptor = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&input, Some(&given));
            ensure!(
                writer.canAddInput(&input),
                "this Mac can't make videos of that size"
            );
            writer.addInput(&input);
            if let Some(sound) = &sound {
                ensure!(
                    writer.canAddInput(&sound.input),
                    "this Mac can't make videos with music"
                );
                writer.addInput(&sound.input);
            }
            anyhow::Ok((writer, input, adaptor))
        })??;
        let writer = Self {
            writer,
            input,
            adaptor,
            sound,
        };
        // SAFETY: it hasn't been started before.
        let started = careful(|| unsafe {
            let started = writer.writer.startWriting();
            if started {
                writer.writer.startSessionAtSourceTime(time(0));
            }
            started
        })?;
        match started {
            true => Ok(writer),
            false => Err(writer.problem()),
        }
    }

    /// How to compress it, and what its colors mean.
    fn settings(size: (u32, u32)) -> Result<Retained<NSDictionary<NSString, AnyObject>>> {
        // SAFETY: these are constants set up by the frameworks.
        unsafe {
            let codec = match size.0 * size.1 <= ANYWHERE {
                true => AVVideoCodecTypeH264,
                // The other one has no room for so many pixels at this rate.
                false => AVVideoCodecTypeHEVC,
            };
            // Colors that every screen can show. The curve is that of the photos: apps
            // that look at it show them as they are, and so do those that don't.
            let colors = table(&[
                (
                    known(AVVideoColorPrimariesKey)?,
                    known(AVVideoColorPrimaries_ITU_R_709_2)?,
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
            let details = table(&[
                (&NSString::from_str("Quality"), &NSNumber::new_f64(QUALITY)),
                // Almost twice as fast in 4K, at the same size.
                (
                    &NSString::from_str("PrioritizeEncodingSpeedOverQuality"),
                    &NSNumber::new_bool(true),
                ),
                (
                    known(AVVideoExpectedSourceFrameRateKey)?,
                    &NSNumber::new_u32(RATE),
                ),
                // For skipping through it.
                (
                    known(AVVideoMaxKeyFrameIntervalDurationKey)?,
                    &NSNumber::new_f64(2.0),
                ),
            ]);
            Ok(table(&[
                (known(AVVideoCodecKey)?, known(codec)?),
                (known(AVVideoWidthKey)?, &NSNumber::new_u32(size.0)),
                (known(AVVideoHeightKey)?, &NSNumber::new_u32(size.1)),
                (known(AVVideoColorPropertiesKey)?, &colors),
                (known(AVVideoCompressionPropertiesKey)?, &details),
            ]))
        }
    }

    /// Makes a picture. See [`super::Video::add`].
    pub fn picture(&mut self, fill: impl FnOnce(&mut [u8], usize)) -> Result<Picture> {
        let picture = autoreleasepool(|_| self.blank())?;
        // SAFETY: it has just been made, so nobody else looks at it. Its pixels stay
        // where they are while it's locked, and there are that many of them.
        unsafe {
            let locked = CVPixelBufferLockBaseAddress(&picture, CVPixelBufferLockFlags(0));
            ensure!(locked == 0, "no room for a picture");
            let row = CVPixelBufferGetBytesPerRow(&picture);
            let start = CVPixelBufferGetBaseAddress(&picture);
            let bytes = row * CVPixelBufferGetHeight(&picture);
            if !start.is_null() {
                fill(slice::from_raw_parts_mut(start.cast(), bytes), row);
            }
            CVPixelBufferUnlockBaseAddress(&picture, CVPixelBufferLockFlags(0));
        }
        Ok(picture)
    }

    /// A picture without anything on it yet.
    fn blank(&self) -> Result<CFRetained<CVPixelBuffer>> {
        // SAFETY: the pool belongs to a video that has been started. What it returns is
        // ours, and the tags are of the types that belong to their names.
        unsafe {
            let pool = careful(|| self.adaptor.pixelBufferPool())?;
            let pool = pool.ok_or_else(|| self.problem())?;
            let mut picture = std::ptr::null_mut();
            CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut picture));
            let picture = NonNull::new(picture).context("no room for a picture")?;
            let picture = CFRetained::from_raw(picture);
            let tags = [
                (
                    kCVImageBufferColorPrimariesKey,
                    kCVImageBufferColorPrimaries_P3_D65,
                ),
                (
                    kCVImageBufferTransferFunctionKey,
                    kCVImageBufferTransferFunction_sRGB,
                ),
            ];
            for (name, value) in tags {
                picture.set_attachment(name, value, CVAttachmentMode::ShouldPropagate);
            }
            Ok(picture)
        }
    }

    /// Whether it has time for the next picture. Fails if it has stopped.
    pub fn wants_pictures(&self) -> Result<bool> {
        // SAFETY: only reads what it's doing.
        unsafe {
            let ready = self.input.isReadyForMoreMediaData();
            match ready || self.writer.status() == AVAssetWriterStatus::Writing {
                true => Ok(ready),
                false => Err(self.problem()),
            }
        }
    }

    /// Shows a picture at this time, which is counted in pictures.
    pub fn add(&mut self, picture: &Picture, at: u32) -> Result<()> {
        // SAFETY: the picture isn't changed any more.
        let added = autoreleasepool(|_| {
            careful(|| unsafe {
                self.adaptor
                    .appendPixelBuffer_withPresentationTime(picture, time(at))
            })
        })?;
        match added {
            true => Ok(()),
            false => Err(self.problem()),
        }
    }

    pub fn wants_sound(&self) -> bool {
        // SAFETY: only reads what it's doing.
        let ready = |sound: &Sound| unsafe { sound.input.isReadyForMoreMediaData() };
        self.sound.as_ref().is_some_and(ready)
    }

    /// Adds sound from this sample on. Returns whether it could.
    pub fn hear(&mut self, samples: &[f32], from: u64) -> Result<bool> {
        let sound = self.sound.as_ref().context("it has no sound")?;
        let packed = autoreleasepool(|_| sound.packed(samples, from))?;
        // SAFETY: nobody changes it any more.
        careful(|| unsafe { sound.input.appendSampleBuffer(&packed) })
    }

    pub fn end_pictures(&mut self) -> Result<()> {
        // SAFETY: no pictures are added after this.
        careful(|| unsafe { self.input.markAsFinished() })
    }

    pub fn end_sound(&mut self) -> Result<()> {
        let Some(sound) = &self.sound else {
            return Ok(());
        };
        // SAFETY: that was all of it.
        careful(|| unsafe { sound.input.markAsFinished() })
    }

    /// Writes the rest. It's as long as this many pictures.
    pub fn finish(&mut self, pictures: u32) -> Result<()> {
        let (send, done) = std::sync::mpsc::channel();
        let end = block2::RcBlock::new(move || _ = send.send(()));
        // SAFETY: it has been started, and nothing is added after this.
        careful(|| unsafe {
            self.writer.endSessionAtSourceTime(time(pictures));
            self.writer.finishWritingWithCompletionHandler(&end);
        })?;
        done.recv()?;
        match unsafe { self.writer.status() } {
            AVAssetWriterStatus::Completed => Ok(()),
            _ => Err(self.problem()),
        }
    }

    fn problem(&self) -> anyhow::Error {
        // SAFETY: only reads what went wrong.
        match unsafe { self.writer.error() } {
            Some(error) => anyhow!("{}", error.localizedDescription()),
            None => anyhow!("macOS stopped making it"),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: only reads what it's doing, or ends that.
        if unsafe { self.writer.status() } == AVAssetWriterStatus::Writing {
            let _ = careful(|| unsafe { self.writer.cancelWriting() });
        }
    }
}

/// When a picture comes.
fn time(pictures: u32) -> CMTime {
    CMTime {
        value: pictures.into(),
        timescale: RATE as i32,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}
