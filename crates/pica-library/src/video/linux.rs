//! GStreamer writes videos on Linux.

use super::{RATE, SOUND_QUALITY};
use crate::{
    frames::convert,
    gstreamer::{Line, Packet, has, lacks},
    music::SAMPLES,
};
use anyhow::{Context, Result};
use std::{fs::File, path::Path, sync::Arc};

/// How good they look, from 51 to 0. That's for the first of [`ENCODERS`].
const QUALITY: u32 = 20;
/// Bits for each pixel, for those who only know that.
const BITS: f64 = 0.12;
/// How far sound is ahead of the pictures, in seconds. All of it would be written, also what
/// comes after the last one.
pub const AHEAD: f64 = 0.0;
/// Somebody who skips through it waits for this many seconds at most.
const SKIP: u32 = 2;
/// So many pictures wait for their turn at most, and so many bytes of sound.
const MOST_PICTURES: usize = 2;
const MOST_SOUND: u64 = SAMPLES as u64 * 4;

/// What compresses the pictures, from the best on. Which of them there are depends on what
/// those who make a system think of patents.
const ENCODERS: [&str; 5] = [
    "x264enc",
    "openh264enc",
    "vah264enc",
    "vah264lpenc",
    "nvh264enc",
];
/// The same for sound.
const SOUNDS: [&str; 4] = ["avenc_aac", "fdkaacenc", "voaacenc", "faac"];

pub struct Writer {
    /// Gone once it's done.
    line: Option<Line>,
    size: (u32, u32),
    room: Vec<u8>,
}

/// One in the form that it's compressed from.
pub type Picture = Arc<Packet>;

impl Writer {
    /// Starts one. Nothing is left of it if that fails. `sound` if there is some.
    pub fn create(path: &Path, size: (u32, u32), sound: Option<bool>) -> Result<Self> {
        let first = |names: &[&'static str]| {
            let name = names.iter().copied().find(|name| has(name));
            name.ok_or_else(|| lacks("that"))
        };
        let line = Self::describe(size, first(&ENCODERS)?, {
            sound.map(|_| first(&SOUNDS)).transpose()?
        });
        // GStreamer would write over one that's there.
        File::create_new(path)?;
        let started = Line::new(&line, Some(path)).and_then(|line| {
            line.start()?;
            Ok(line)
        });
        let line = started.inspect_err(|_| {
            // It was made just now, and nothing is in it.
            let _ = std::fs::remove_file(path);
        })?;
        Ok(Self {
            line: Some(line),
            size,
            room: Vec::new(),
        })
    }

    fn describe((width, height): (u32, u32), encoder: &str, sound: Option<&str>) -> String {
        let bits = (width * height * RATE) as f64 * BITS / 1000.0;
        let often = SKIP * RATE;
        // With pictures that need a later one, all of them come a bit late.
        let how = match encoder {
            "x264enc" => format!(
                "pass=qual quantizer={QUALITY} speed-preset=veryfast bframes=0 \
                 key-int-max={often}"
            ),
            "openh264enc" => format!("bitrate={} gop-size={often}", bits as u32 * 1000),
            "nvh264enc" => format!("bitrate={} gop-size={often}", bits as u32),
            _ => format!("bitrate={} key-int-max={often} b-frames=0", bits as u32),
        };
        // Some compress into the form of a broadcast, and only this makes that of a file.
        let form = if has("h264parse") { "! h264parse" } else { "" };
        // Colors that every screen can show. The curve is that of the photos: apps that look
        // at it show them as they are, and so do those that don't.
        let pictures = format!(
            "mp4mux name=all ! filesink name=file \
             appsrc name=pictures format=time caps=\"video/x-raw,format=NV12,width={width},\
             height={height},framerate={RATE}/1,pixel-aspect-ratio=1/1,\
             interlace-mode=progressive,colorimetry=(string)2:3:7:1\" \
             ! queue max-size-buffers=8 max-size-bytes=0 max-size-time=0 \
             ! videoconvert ! {encoder} {how} {form} ! all."
        );
        let Some(sound) = sound else {
            return pictures;
        };
        format!(
            "{pictures} appsrc name=sound format=time caps=\"audio/x-raw,format=S16LE,\
             layout=interleaved,channels=2,rate={SAMPLES}\" ! queue ! audioconvert \
             ! {sound} bitrate={SOUND_QUALITY} ! all."
        )
    }

    fn line(&self) -> Result<&Line> {
        self.line.as_ref().context("it's done")
    }

    /// Makes a picture. See [`super::Video::add`].
    pub fn picture(&mut self, fill: impl FnOnce(&mut [u8], usize)) -> Result<Picture> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        self.room.resize(width * height * 4, 0);
        fill(&mut self.room, width * 4);
        let row = width.next_multiple_of(4);
        let packet = Packet::new(row * height * 3 / 2, |to| {
            convert(&self.room, width, height, row, to);
        })?;
        Ok(Arc::new(packet))
    }

    /// Whether it has time for the next picture.
    pub fn wants_pictures(&self) -> Result<bool> {
        let line = self.line()?;
        if let Some(trouble) = line.trouble() {
            return Err(trouble);
        }
        let one = (self.size.0 * self.size.1 * 3 / 2) as usize;
        Ok(line.waiting(c"pictures")? < (one * MOST_PICTURES) as u64)
    }

    /// Shows a picture at this time, which is counted in pictures.
    pub fn add(&mut self, picture: &Picture, at: u32) -> Result<()> {
        let rate = RATE as f64;
        let line = self.line()?;
        line.push(c"pictures", picture, at as f64 / rate, 1.0 / rate)
    }

    pub fn wants_sound(&self) -> bool {
        let waiting = self.line().and_then(|line| line.waiting(c"sound"));
        waiting.is_ok_and(|waiting| waiting < MOST_SOUND)
    }

    /// Adds sound from this sample on. Returns whether it could.
    pub fn hear(&mut self, samples: &[f32], from: u64) -> Result<bool> {
        let packet = Packet::new(samples.len() * 2, |to| {
            for (to, sample) in to.as_chunks_mut().0.iter_mut().zip(samples) {
                let sample = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round();
                *to = (sample as i16).to_le_bytes();
            }
        })?;
        let rate = SAMPLES as f64;
        let takes = samples.len() as f64 / 2.0 / rate;
        let line = self.line()?;
        line.push(c"sound", &packet, from as f64 / rate, takes)?;
        Ok(true)
    }

    pub fn end_pictures(&mut self) -> Result<()> {
        self.line()?.end(c"pictures")
    }

    pub fn end_sound(&mut self) -> Result<()> {
        self.line()?.end(c"sound")
    }

    /// Writes the rest.
    pub fn finish(&mut self, _: u32) -> Result<()> {
        self.line()?.finish()?;
        self.line = None;
        Ok(())
    }
}
