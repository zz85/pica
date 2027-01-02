//! macOS reads videos back.

use crate::video::{known, table};
use anyhow::{Context, Result, anyhow};
use objc2::{AnyThread, rc::Retained};
use objc2_av_foundation::*;
use objc2_core_foundation::CFString;
use objc2_core_video::*;
use objc2_foundation::{NSNumber, NSString, NSURL};
use pica_edit::Pixels;
use std::{path::Path, slice};

pub struct Watch {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
}

impl Watch {
    pub fn open(path: &Path) -> Result<Self> {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: the file isn't changed any more, and the table has the right types.
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            #[allow(deprecated, reason = "a test can wait")]
            let tracks = asset.tracksWithMediaType(known(AVMediaTypeVideo)?);
            let track = tracks.firstObject().context("there's no video in it")?;
            let kind: &CFString = kCVPixelBufferPixelFormatTypeKey;
            let kind: &NSString = kind.as_ref();
            let wanted = table(&[(kind, &NSNumber::new_u32(kCVPixelFormatType_32BGRA))]);
            let output = AVAssetReaderTrackOutput::initWithTrack_outputSettings(
                AVAssetReaderTrackOutput::alloc(),
                &track,
                Some(&wanted),
            );
            let reader = AVAssetReader::initWithAsset_error(AVAssetReader::alloc(), &asset)
                .map_err(|error| anyhow!("{}", error.localizedDescription()))?;
            reader.addOutput(&output);
            anyhow::ensure!(reader.startReading(), "it can't be read");
            Ok(Self { reader, output })
        }
    }

    /// The next picture and when it comes, in seconds. Its colors are those of sRGB.
    pub fn picture(&mut self) -> Result<Option<(f64, Pixels)>> {
        // SAFETY: the picture is ours, and stays where it is while it's locked.
        unsafe {
            let Some(sample) = self.output.copyNextSampleBuffer() else {
                return match self.reader.error() {
                    Some(error) => Err(anyhow!("{}", error.localizedDescription())),
                    None => Ok(None),
                };
            };
            let time = sample.presentation_time_stamp();
            let picture = sample.image_buffer().context("there's no picture")?;
            CVPixelBufferLockBaseAddress(&picture, CVPixelBufferLockFlags::ReadOnly);
            let (width, height) = (
                CVPixelBufferGetWidth(&picture),
                CVPixelBufferGetHeight(&picture),
            );
            let row = CVPixelBufferGetBytesPerRow(&picture);
            let start = CVPixelBufferGetBaseAddress(&picture).cast::<u8>();
            let bytes = slice::from_raw_parts(start, row * height);
            let lines = bytes
                .chunks(row)
                .flat_map(|line| line[..width * 4].chunks(4));
            let rgba = lines.flat_map(|c| [c[2], c[1], c[0], 255]).collect();
            CVPixelBufferUnlockBaseAddress(&picture, CVPixelBufferLockFlags::ReadOnly);
            let (width, height) = (width as u32, height as u32);
            let pixels = Pixels {
                width,
                height,
                rgba,
            };
            Ok(Some((time.value as f64 / time.timescale as f64, pixels)))
        }
    }
}
