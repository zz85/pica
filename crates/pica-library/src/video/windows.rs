//! Windows writes videos, and compresses them with the part of the graphics card that's made
//! for it, if there's one.

use super::{ANYWHERE, RATE, SOUND_QUALITY};
use crate::{
    foundation::{attributes, buffer, kind, reason, sample, set_pair, writer},
    music::SAMPLES,
};
use anyhow::{Context, Result, ensure};
use pica_edit::{
    color::{decode, encode},
    elsewhere::for_everyone,
};
use rayon::prelude::*;
use std::{fs, path::Path, sync::LazyLock};
use windows::{Win32::Media::MediaFoundation::*, core::GUID};

/// How good they look, from 1 to 100.
const QUALITY: u32 = 75;
/// Bits for each pixel, for those who only know that.
const BITS: f64 = 0.12;
/// How far sound is ahead of the pictures, in seconds. All of it would be written, also what
/// comes after the last one.
pub const AHEAD: f64 = 0.0;
/// Somebody who skips through it waits for this many seconds at most.
const SKIP: u32 = 2;

pub struct Writer {
    /// Gone once it's done.
    open: Option<Open>,
    size: (u32, u32),
    room: Vec<u8>,
}

struct Open {
    file: IMFByteStream,
    writer: IMFSinkWriter,
    pictures: u32,
    sound: Option<u32>,
}

impl Drop for Open {
    fn drop(&mut self) {
        // Otherwise it can't be renamed or removed.
        // SAFETY: nobody writes to it any more.
        unsafe {
            let _ = self.writer.Flush(MF_SINK_WRITER_ALL_STREAMS.0);
            let _ = self.file.Close();
        }
    }
}

/// One in the form that it's compressed from, which is how bright it is, and the colors at
/// half the size.
pub type Picture = IMFMediaBuffer;

impl Writer {
    /// Starts one. Nothing is left of it if that fails. `sound` if there is some.
    pub fn create(path: &Path, size: (u32, u32), sound: Option<bool>) -> Result<Self> {
        // The newer way takes half as much room, but not every computer has it.
        let newer = (size.0 * size.1 > ANYWHERE).then_some(MFVideoFormat_HEVC);
        let mut wrong = None;
        for compressed in newer.into_iter().chain([MFVideoFormat_H264]) {
            // What a graphics card can't do, the computer does by itself.
            for (fast, good) in [(true, true), (true, false), (false, true), (false, false)] {
                match Open::new(path, size, &compressed, sound.is_some(), fast, good) {
                    Ok(open) => {
                        return Ok(Self {
                            open: Some(open),
                            size,
                            room: Vec::new(),
                        });
                    }
                    Err(Failed::Before(error)) => return Err(error),
                    Err(Failed::Later(error)) => {
                        let _ = fs::remove_file(path);
                        wrong = Some(error);
                    }
                }
            }
        }
        Err(wrong.expect("it was tried"))
    }

    fn open(&self) -> Result<&Open> {
        self.open.as_ref().context("it's done")
    }

    /// Makes a picture. See [`super::Video::add`].
    pub fn picture(&mut self, fill: impl FnOnce(&mut [u8], usize)) -> Result<Picture> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        self.room.resize(width * height * 4, 0);
        fill(&mut self.room, width * 4);
        buffer(width * height * 3 / 2, |to| {
            convert(&self.room, width, height, to);
        })
    }

    /// Whether it has time for the next picture. It waits by itself when that's added.
    pub fn wants_pictures(&self) -> Result<bool> {
        Ok(true)
    }

    /// Shows a picture at this time, which is counted in pictures.
    pub fn add(&mut self, picture: &Picture, at: u32) -> Result<()> {
        let rate = RATE as f64;
        let sample = sample(picture, at as f64 / rate, 1.0 / rate)?;
        let open = self.open()?;
        // SAFETY: nobody changes it any more.
        unsafe { open.writer.WriteSample(open.pictures, &sample) }.map_err(reason)
    }

    pub fn wants_sound(&self) -> bool {
        true
    }

    /// Adds sound from this sample on. Returns whether it could.
    pub fn hear(&mut self, samples: &[f32], from: u64) -> Result<bool> {
        let packed = buffer(samples.len() * 2, |to| {
            for (to, sample) in to.as_chunks_mut().0.iter_mut().zip(samples) {
                let sample = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round();
                *to = (sample as i16).to_le_bytes();
            }
        })?;
        let rate = SAMPLES as f64;
        let takes = samples.len() as f64 / 2.0 / rate;
        let sample = sample(&packed, from as f64 / rate, takes)?;
        let open = self.open()?;
        let stream = open.sound.context("it has no sound")?;
        // SAFETY: as above.
        unsafe { open.writer.WriteSample(stream, &sample) }.map_err(reason)?;
        Ok(true)
    }

    /// It learns from the last one that there are no more.
    pub fn end_pictures(&mut self) -> Result<()> {
        Ok(())
    }

    pub fn end_sound(&mut self) -> Result<()> {
        Ok(())
    }

    /// Writes the rest.
    pub fn finish(&mut self, _: u32) -> Result<()> {
        // SAFETY: nothing is added after this.
        unsafe { self.open()?.writer.Finalize() }.map_err(reason)?;
        self.open = None;
        Ok(())
    }
}

enum Failed {
    /// There's no file yet, or somebody else's.
    Before(anyhow::Error),
    Later(anyhow::Error),
}

impl Open {
    /// `fast` if the graphics card should do it, and `good` if it should look the same all
    /// the time, rather than take the same room.
    fn new(
        path: &Path,
        size: (u32, u32),
        compressed: &GUID,
        has_sound: bool,
        fast: bool,
        good: bool,
    ) -> Result<Self, Failed> {
        let wishes = || -> Result<IMFAttributes> {
            let wishes = attributes()?;
            unsafe {
                let card = MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS;
                wishes.SetUINT32(&card, fast.into())?;
                wishes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            }
            Ok(wishes)
        };
        let wishes = wishes().map_err(Failed::Before)?;
        let (file, writer) = writer(path, &wishes).map_err(|error| match path.exists() {
            // Made, but there's nothing that could write to it.
            true => Failed::Later(error),
            false => Failed::Before(error),
        })?;
        let mut open = Self {
            file,
            writer,
            pictures: 0,
            sound: None,
        };
        match open.set_up(size, compressed, has_sound, good) {
            Ok(()) => Ok(open),
            Err(error) => {
                drop(open);
                Err(Failed::Later(error))
            }
        }
    }

    fn set_up(
        &mut self,
        size: (u32, u32),
        compressed: &GUID,
        has_sound: bool,
        good: bool,
    ) -> Result<()> {
        let pictures = |subtype: &GUID| -> Result<IMFMediaType> {
            let kind = kind(&MFMediaType_Video, subtype)?;
            set_pair(&kind, &MF_MT_FRAME_SIZE, size)?;
            set_pair(&kind, &MF_MT_FRAME_RATE, (RATE, 1))?;
            set_pair(&kind, &MF_MT_PIXEL_ASPECT_RATIO, (1, 1))?;
            // Colors that every screen can show. The curve is that of the photos: apps
            // that look at it show them as they are, and so do those that don't.
            for (name, value) in [
                (MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0),
                (MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
                (MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_sRGB.0),
                (MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
                (MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
            ] {
                unsafe { kind.SetUINT32(&name, value as u32) }.map_err(reason)?;
            }
            Ok(kind)
        };
        // SAFETY: everything has the type that it's documented to have. That goes for all
        // of these.
        unsafe {
            let into = pictures(compressed)?;
            let bits = (size.0 * size.1 * RATE) as f64 * BITS;
            into.SetUINT32(&MF_MT_AVG_BITRATE, bits as u32)?;
            if *compressed == MFVideoFormat_H264 {
                let high = eAVEncH264VProfile_High.0 as u32;
                into.SetUINT32(&MF_MT_MPEG2_PROFILE, high)?;
            }
            self.pictures = self.writer.AddStream(&into).map_err(reason)?;
            let wishes = attributes()?;
            wishes.SetUINT32(&CODECAPI_AVEncMPVGOPSize, SKIP * RATE)?;
            // With pictures that need a later one, all of them come a bit late.
            wishes.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            if good {
                let way = eAVEncCommonRateControlMode_Quality.0 as u32;
                wishes.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, way)?;
                wishes.SetUINT32(&CODECAPI_AVEncCommonQuality, QUALITY)?;
            }
            let from = pictures(&MFVideoFormat_NV12)?;
            from.SetUINT32(&MF_MT_DEFAULT_STRIDE, size.0)?;
            self.writer
                .SetInputMediaType(self.pictures, &from, &wishes)
                .map_err(reason)?;
            if has_sound {
                let sound = |subtype: &GUID, bytes: u32| -> Result<IMFMediaType> {
                    let kind = kind(&MFMediaType_Audio, subtype)?;
                    kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                    kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLES)?;
                    kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    kind.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                    Ok(kind)
                };
                let into = sound(&MFAudioFormat_AAC, SOUND_QUALITY / 8)?;
                let stream = self.writer.AddStream(&into).map_err(reason)?;
                let from = sound(&MFAudioFormat_PCM, SAMPLES * 4)?;
                from.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
                self.writer
                    .SetInputMediaType(stream, &from, None)
                    .map_err(reason)?;
                self.sound = Some(stream);
            }
            self.writer.BeginWriting().map_err(reason)?;
        }
        ensure!(self.pictures != self.sound.unwrap_or(u32::MAX), "it's odd");
        Ok(())
    }
}

/// How much light each number is, and the other way round for this many steps.
static LIGHT: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|at| decode(at as f32 / 255.0)));
const STEPS: usize = 8192;
static NUMBERS: LazyLock<Vec<f32>> = LazyLock::new(|| {
    let all = 0..=STEPS;
    all.map(|at| encode(at as f32 / STEPS as f32)).collect()
});

/// Turns blue, green and red of Display P3 into what's compressed, in colors that every
/// screen can show.
fn convert(from: &[u8], width: usize, height: usize, to: &mut [u8]) {
    let (bright, colorful) = to.split_at_mut(width * height);
    let (light, numbers) = (&*LIGHT, &*NUMBERS);
    let lines = bright
        .par_chunks_mut(2 * width)
        .zip(colorful.par_chunks_mut(width));
    lines.enumerate().for_each(|(pair, (bright, colorful))| {
        let mut last = ([0; 3], [0.0; 3]);
        for x in (0..width).step_by(2) {
            let mut sum = [0.0; 2];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let at = ((2 * pair + dy) * width + x + dx) * 4;
                let pixel = [from[at + 2], from[at + 1], from[at]];
                // Most are the same as the one before.
                if pixel != last.0 {
                    let seen = for_everyone(pixel.map(|c| light[c as usize]));
                    let [r, g, b] = seen.map(|c| numbers[(c * STEPS as f32 + 0.5) as usize]);
                    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    last = (pixel, [y, (b - y) / 1.8556, (r - y) / 1.5748]);
                }
                let [y, u, v] = last.1;
                bright[dy * width + x + dx] = (16.0 + 219.0 * y).round() as u8;
                (sum[0], sum[1]) = (sum[0] + u, sum[1] + v);
            }
            for (to, sum) in colorful[x..x + 2].iter_mut().zip(sum) {
                *to = (128.0 + 224.0 * sum / 4.0).round() as u8;
            }
        }
    });
}
