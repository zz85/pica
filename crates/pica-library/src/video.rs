//! Saves videos, one picture after the other. The system does the compressing.

#[cfg_attr(target_os = "macos", path = "video/mac.rs")]
#[cfg_attr(windows, path = "video/windows.rs")]
#[cfg_attr(target_os = "linux", path = "video/linux.rs")]
mod own;

use crate::{
    export::{SPARE, file_name, names},
    music::{self, Songs},
    system::{rename_new, room},
};
use anyhow::{Context, Result, bail, ensure};
use own::Writer;
#[cfg(target_os = "macos")]
pub(crate) use own::{careful, known, table};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

/// Pictures in a second.
pub const RATE: u32 = 60;
/// Up to this many pixels, a video plays on anything there is.
#[cfg(not(target_os = "linux"))]
const ANYWHERE: u32 = 1920 * 1080;
/// Bits for a second of music.
const SOUND_QUALITY: u32 = 192_000;
/// How long the music takes to fade away at the end, and at most how fast, in seconds.
const FADE: f64 = 3.0;
const FADE_LEAST: f64 = 0.5;
/// A video that's being written. Without [`finish`](Self::finish), there won't be one.
pub struct Video {
    /// Gone once it's done.
    writer: Option<Writer>,
    folder: PathBuf,
    name: String,
    /// Where it is until it's done.
    half: PathBuf,
    last: Option<own::Picture>,
    pictures: u32,
    sound: Option<Sound>,
}

/// What's heard in a video.
pub enum Heard {
    Nothing,
    /// Songs, which fade away at its end.
    Songs(Songs),
    /// What comes with each picture, for [`Video::hear`].
    Own,
}

enum Source {
    Songs(Songs),
    /// What's there already and hasn't been written yet.
    Own(Vec<f32>),
}

/// The sound of a video.
struct Sound {
    source: Source,
    /// How many samples there are so far, for each ear.
    written: u64,
    /// How loud it is now, from 0 to 1, and when it has to be silent.
    loud: f64,
    end: Option<f64>,
    /// How long it takes for that.
    fade: f64,
}

impl Sound {
    /// Writes sound up to this time, as far as it's wanted now, and there. Returns whether it
    /// has come that far.
    fn play(&mut self, writer: &mut Writer, until: f64) -> Result<bool> {
        let until = (until * music::SAMPLES as f64).round() as u64;
        let own = match &self.source {
            Source::Songs(_) => u64::MAX,
            Source::Own(samples) => self.written + samples.len() as u64 / 2,
        };
        let (wanted, until) = (until, until.min(own));
        while self.written < until && writer.wants_sound() {
            let some = (until - self.written).min(music::SAMPLES as u64 / 10);
            let mut samples = vec![0.0; 2 * some as usize];
            match &mut self.source {
                Source::Songs(songs) => songs.read(&mut samples)?,
                Source::Own(there) => {
                    let from = there.drain(..samples.len());
                    samples
                        .iter_mut()
                        .zip(from)
                        .for_each(|(to, from)| *to = from);
                }
            }
            let fades = matches!(self.source, Source::Songs(_));
            let step = 1.0 / (FADE_LEAST * music::SAMPLES as f64);
            for (at, both) in samples.chunks_mut(2).enumerate() {
                let now = (self.written + at as u64) as f64 / music::SAMPLES as f64;
                let wanted = self
                    .end
                    .filter(|_| fades)
                    .map_or(1.0, |end| ((end - now) / self.fade).clamp(0.0, 1.0));
                self.loud += (wanted - self.loud).clamp(-step, step);
                // To the ear, half of that is still most of it.
                let loud = (self.loud * self.loud) as f32;
                both.iter_mut().for_each(|sample| *sample *= loud);
            }
            if !writer.hear(&samples, self.written)? {
                // The pictures will say why.
                return Ok(false);
            }
            self.written += some;
        }
        Ok(self.written >= wanted)
    }
}

impl Video {
    /// Starts one that will be in a folder. It's called like this, unless something there
    /// has that name.
    pub fn create(folder: &Path, name: &str, size: (u32, u32), heard: Heard) -> Result<Self> {
        let even = size.0.is_multiple_of(2) && size.1.is_multiple_of(2);
        ensure!(even, "bad size");
        // Visible, so that nobody wonders what takes up the room if Pica never gets
        // to finish it.
        let name = file_name(name, "Slideshow");
        let unfinished = format!("{name} (unfinished)");
        let half = names(folder, &unfinished, "mp4").find(|path| path.symlink_metadata().is_err());
        let half = half.context("no name is free")?;
        let source = match heard {
            Heard::Nothing => None,
            Heard::Songs(songs) => Some(Source::Songs(songs)),
            Heard::Own => Some(Source::Own(Vec::new())),
        };
        let comes_with_them = source
            .as_ref()
            .map(|source| matches!(source, Source::Own(_)));
        Ok(Self {
            writer: Some(Writer::create(&half, size, comes_with_them)?),
            folder: folder.to_owned(),
            name,
            half,
            last: None,
            pictures: 0,
            sound: source.map(|source| Sound {
                source,
                written: 0,
                loud: 1.0,
                end: None,
                fade: FADE,
            }),
        })
    }

    fn writer(&mut self) -> Result<&mut Writer> {
        self.writer.as_mut().context("it's done")
    }

    /// Adds a picture. `fill` gets room for its pixels, which are blue, green, red and
    /// something that doesn't matter, and the number of bytes from one line to the next.
    pub fn add(&mut self, fill: impl FnOnce(&mut [u8], usize)) -> Result<()> {
        self.last = Some(self.writer()?.picture(fill)?);
        self.again()
    }

    /// Adds what's heard with the next picture, left and right by turns, if that's what there
    /// should be. It takes a [`RATE`]th of a second.
    pub fn hear(&mut self, samples: &[f32]) {
        if let Some(Sound {
            source: Source::Own(there),
            ..
        }) = &mut self.sound
        {
            there.extend_from_slice(samples);
        }
    }

    /// Shows the last picture for longer.
    pub fn again(&mut self) -> Result<()> {
        let picture = self.last.clone().context("there's no picture yet")?;
        if self.pictures.is_multiple_of(RATE) {
            ensure!(room(&self.folder) > SPARE, "the disk is almost full");
        }
        while !self.writer()?.wants_pictures()? {
            self.play_on()?;
            // It has enough to do for now.
            thread::sleep(Duration::from_micros(500));
        }
        let at = self.pictures;
        self.writer()?.add(&picture, at)?;
        self.pictures += 1;
        self.play_on()
    }

    fn play_on(&mut self) -> Result<()> {
        let until = self.seconds() + own::AHEAD;
        if let Some((sound, writer)) = self.sound.as_mut().zip(self.writer.as_mut()) {
            sound.play(writer, until)?;
        }
        Ok(())
    }

    /// Says how long it still goes on, as soon as that's known. The music fades away
    /// until then.
    pub fn ends_in(&mut self, seconds: Option<f64>) {
        let now = self.seconds();
        if let Some(sound) = &mut self.sound {
            let end = seconds.map(|seconds| now + seconds);
            if let Some(end) = end.filter(|_| sound.end.is_none()) {
                // It's further than the pictures, so there may not be time for all of it.
                let left = end - sound.written as f64 / music::SAMPLES as f64;
                sound.fade = left.clamp(FADE_LEAST, FADE);
            }
            sound.end = end;
        }
    }

    /// How long it is, in seconds.
    pub fn seconds(&self) -> f64 {
        self.pictures as f64 / RATE as f64
    }

    /// Writes the rest and gives it its name. Never replaces a file. Returns where it is.
    pub fn finish(mut self) -> Result<PathBuf> {
        let end = self.seconds();
        let pictures = self.pictures;
        self.writer()?.end_pictures()?;
        while let Some((sound, writer)) = self.sound.as_mut().zip(self.writer.as_mut()) {
            sound.end = Some(end);
            if let Source::Own(there) = &mut sound.source {
                // It's silent where nobody said anything.
                let all = 2 * (end * music::SAMPLES as f64).round() as usize;
                let missing = all.saturating_sub(2 * sound.written as usize);
                there.resize(missing.max(there.len()), 0.0);
            }
            if sound.play(writer, end)? {
                writer.end_sound()?;
                break;
            }
            writer.wants_pictures()?;
            thread::sleep(Duration::from_micros(500));
        }
        self.last = None;
        self.writer()?.finish(pictures)?;
        self.writer = None;
        for path in names(&self.folder, &self.name, "mp4") {
            match rename_new(&self.half, &path) {
                Ok(()) => return Ok(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        bail!("no name is free")
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        (self.last, self.writer) = (None, None);
        // Ours, and only half of it. If it's done, it isn't there any more.
        let _ = std::fs::remove_file(&self.half);
    }
}

#[cfg(all(test, feature = "watch"))]
mod tests {
    use super::*;
    use crate::watch::{Watch, listen, tone};
    use std::{collections::HashSet, fs};

    /// Fills a picture with one color.
    fn paint([red, green, blue]: [u8; 3]) -> impl FnOnce(&mut [u8], usize) {
        move |pixels, _| {
            for pixel in pixels.as_chunks_mut().0 {
                *pixel = [blue, green, red, 255];
            }
        }
    }

    fn files(folder: &Path) -> HashSet<String> {
        let name = |file: std::io::Result<fs::DirEntry>| file.unwrap().file_name();
        let files = fs::read_dir(folder).unwrap().map(name);
        files.map(|name| name.into_string().unwrap()).collect()
    }

    #[test]
    fn a_video_has_all_pictures_in_their_colors() {
        // The green of sRGB, a gray and a red, as they're called in Display P3, and what
        // they are in sRGB.
        const COLORS: [([u8; 3], [u8; 3]); 3] = [
            ([117, 251, 76], [0, 255, 0]),
            ([120, 120, 120], [120, 120, 120]),
            ([180, 60, 50], [195, 48, 40]),
        ];
        // One for each way to compress them.
        for size in [(640, 360), (2560, 1440)] {
            let folder = tempfile::tempdir().unwrap();
            let mut video = Video::create(folder.path(), "Colors", size, Heard::Nothing).unwrap();
            for (color, _) in COLORS {
                video.add(paint(color)).unwrap();
                for _ in 1..20 {
                    video.again().unwrap();
                }
            }
            assert_eq!(video.seconds(), 1.0);
            let path = video.finish().unwrap();
            assert_eq!(path, folder.path().join("Colors.mp4"));
            assert_eq!(files(folder.path()).len(), 1);

            let mut watch = Watch::open(&path).unwrap();
            let mut seen = 0;
            while let Some((time, picture)) = watch.picture().unwrap() {
                let is_then = (time - seen as f64 / 60.0).abs() < 1e-6;
                assert!(is_then, "{size:?}: picture {seen} is at {time}");
                assert_eq!((picture.width, picture.height), size);
                let middle = (size.1 / 2 * size.0 + size.0 / 2) as usize;
                let (_, want) = COLORS[seen / 20];
                for (got, want) in picture.rgba[4 * middle..].iter().zip(want) {
                    assert!(got.abs_diff(want) <= 4, "{seen}: {got} isn't {want}");
                }
                seen += 1;
            }
            assert_eq!(seen, 60);
        }
    }

    /// How loud a part of some sound is, and how high. Both ears hear the same.
    fn hear(samples: &[f32], from: f64, to: f64) -> (f32, f64) {
        let at = |seconds: f64| (seconds * music::SAMPLES as f64) as usize * 2;
        let part: Vec<f32> = samples[at(from)..at(to)]
            .iter()
            .step_by(2)
            .copied()
            .collect();
        let loud = part
            .iter()
            .fold(0.0, |most: f32, sample| most.max(sample.abs()));
        let ups = part.windows(2).filter(|two| two[0] < 0.0 && two[1] >= 0.0);
        (loud, ups.count() as f64 / (to - from))
    }

    #[test]
    fn a_video_has_its_music_over_and_over_and_it_fades() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        let songs = [place("low.wav"), place("high.wav")];
        // Neither is as many samples a second as the video has, or as long.
        tone(&songs[0], 400, 1.5, 44_100).unwrap();
        tone(&songs[1], 1000, 0.5, 22_050).unwrap();
        let songs = Songs::open(&songs).unwrap();
        let mut video =
            Video::create(folder.path(), "Loud", (320, 180), Heard::Songs(songs)).unwrap();
        for picture in 0..60 * 8 {
            video.ends_in((picture >= 60 * 4).then(|| (60 * 8 - picture) as f64 / 60.0));
            video.add(paint([90; 3])).unwrap();
        }
        let path = video.finish().unwrap();
        let samples = listen(&path).unwrap();
        let seconds = samples.len() as f64 / 2.0 / music::SAMPLES as f64;
        assert!((seconds - 8.0).abs() < 0.1, "{seconds}");
        for (from, to, high) in [
            (0.1, 1.4, 400.0),
            (1.6, 1.9, 1000.0),
            (2.1, 3.4, 400.0),
            (3.6, 3.9, 1000.0),
            (4.1, 4.9, 400.0),
        ] {
            let (loud, how_high) = hear(&samples, from, to);
            assert!((how_high - high).abs() < 8.0, "{from}: {how_high}");
            assert!((loud - 0.5).abs() < 0.06, "{from}: {loud}");
        }
        let fades = [4.8, 5.4, 6.0, 6.6, 7.2].map(|at| hear(&samples, at, at + 0.1).0);
        assert!(fades.is_sorted_by(|a, b| *a > b + 0.01), "{fades:?}");
        assert!(hear(&samples, 7.9, 7.98).0 < 0.01);
        // The pictures are all there, too.
        let mut watch = Watch::open(&path).unwrap();
        let next = || watch.picture().unwrap();
        assert_eq!(std::iter::from_fn(next).count(), 60 * 8);
    }

    #[test]
    fn what_is_no_music_is_known_before() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        tone(&place("good.wav"), 400, 0.2, 44_100).unwrap();
        fs::write(place("notes.mp3"), "la la la").unwrap();
        let open = |names: &[&str]| {
            let songs: Vec<PathBuf> = names.iter().map(|name| place(name)).collect();
            Songs::open(&songs).err().map(|error| format!("{error:#}"))
        };
        assert_eq!(open(&["good.wav"]), None);
        assert!(open(&[]).is_some());
        let bad = open(&["good.wav", "notes.mp3"]).unwrap();
        assert!(bad.contains("“notes.mp3” can't be played"), "{bad}");
        let gone = open(&["gone.m4a"]).unwrap();
        assert_eq!(gone, "“gone.m4a” isn't there any more");
        // A video without sound isn't music either.
        let mut video = Video::create(folder.path(), "Quiet", (320, 180), Heard::Nothing).unwrap();
        video.add(paint([90; 3])).unwrap();
        video.finish().unwrap();
        assert!(open(&["Quiet.mp4"]).unwrap().contains("no sound"));

        // Of all that the user chose, what's good stays.
        let album = place("album");
        fs::create_dir(&album).unwrap();
        for name in ["2 second.wav", "1 first.wav"] {
            tone(&album.join(name), 400, 0.2, 44_100).unwrap();
        }
        fs::write(album.join("cover.jpg"), "a picture").unwrap();
        let first = [album.join("1 first.wav"), album.join("2 second.wav")];
        let (songs, wrong) = music::find(std::slice::from_ref(&album));
        assert!(songs == first && wrong.is_none(), "{songs:?}, {wrong:?}");
        let (songs, wrong) = music::find(&[place("notes.mp3"), place("good.wav"), album]);
        assert_eq!(songs, [&[place("good.wav")][..], &first].concat());
        assert!(wrong.unwrap().to_string().contains("notes.mp3"));
        fs::create_dir(place("empty")).unwrap();
        let (songs, wrong) = music::find(&[place("empty")]);
        assert!(songs.is_empty());
        assert_eq!(wrong.unwrap().to_string(), "There's no music in “empty”");
    }

    #[test]
    fn nothing_is_replaced_and_nothing_half_done_stays() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name: &str| folder.path().join(name);
        fs::write(place("Trip.mp4"), "mine").unwrap();
        fs::write(place("Trip (unfinished).mp4"), "mine, too").unwrap();
        let start = || {
            let mut video =
                Video::create(folder.path(), "Trip", (320, 180), Heard::Nothing).unwrap();
            video.add(paint([90; 3])).unwrap();
            video
        };
        assert_eq!(start().finish().unwrap(), place("Trip 2.mp4"));
        let before = files(folder.path());
        assert_eq!(before.len(), 3);

        // One that's stopped is gone, also if there was nothing in it.
        let video = start();
        assert!(files(folder.path()).len() == 4 && place("Trip (unfinished) 2.mp4").exists());
        drop(video);
        drop(Video::create(folder.path(), "Trip", (320, 180), Heard::Nothing).unwrap());
        assert_eq!(files(folder.path()), before);
        assert_eq!(fs::read(place("Trip.mp4")).unwrap(), b"mine");
        assert_eq!(
            fs::read(place("Trip (unfinished).mp4")).unwrap(),
            b"mine, too"
        );

        // Any words make a name, but not one that's too long for a file.
        let long = "/é".repeat(200);
        let mut video = Video::create(folder.path(), &long, (320, 180), Heard::Nothing).unwrap();
        video.add(paint([90; 3])).unwrap();
        let path = video.finish().unwrap();
        assert!(path.file_name().unwrap().len() < 255 && path.parent() == Some(folder.path()));
        fs::remove_file(path).unwrap();

        // Where there's no folder, there's a reason and no video.
        assert!(Video::create(&place("nowhere"), "Trip", (320, 180), Heard::Nothing).is_err());
        assert!(Video::create(folder.path(), "Trip", (321, 180), Heard::Nothing).is_err());
        assert_eq!(files(folder.path()), before);
    }
}
