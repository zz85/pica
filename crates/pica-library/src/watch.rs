//! Reads videos back, to see whether what was saved is what it should be. Also makes what
//! cameras make, to see whether that's understood.

use crate::{
    media,
    music::{Song, Songs},
    video::{Heard, RATE, Video, known, table},
};
use anyhow::{Context, Result, anyhow, ensure};
use objc2::{AnyThread, rc::Retained};
use objc2_av_foundation::*;
use objc2_core_foundation::CFString;
use objc2_core_video::*;
use objc2_foundation::{NSNumber, NSString, NSURL};
use pica_edit::Pixels;
use std::{
    f64::consts::TAU,
    fs,
    path::{Path, PathBuf},
    slice,
};

/// All that can be heard in a file, left and right by turns.
pub fn listen(path: &Path) -> Result<Vec<f32>> {
    let (song, mut samples) = (Song::open(path)?, Vec::new());
    while song.read(&mut samples)?.is_some() {}
    Ok(samples)
}

/// Writes a song of one note, half as loud as it could be. `rate` is samples in a second.
pub fn tone(path: &Path, hertz: u32, seconds: f64, rate: u32) -> Result<()> {
    let samples = (0..(seconds * rate as f64) as u32).flat_map(|at| {
        let wave = (at as f64 / rate as f64 * hertz as f64 * TAU).sin();
        ((wave * 0.5 * i16::MAX as f64) as i16).to_le_bytes()
    });
    let samples: Vec<u8> = samples.collect();
    let length = samples.len() as u32;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + length).to_le_bytes());
    file.extend(b"WAVEfmt ");
    // Plain numbers, for one ear, two bytes for each.
    for (number, bytes) in [
        (16, 4),
        (1, 2),
        (1, 2),
        (rate, 4),
        (2 * rate, 4),
        (2, 2),
        (16, 2),
    ] {
        file.extend(&number.to_le_bytes()[..bytes]);
    }
    file.extend(b"data");
    file.extend(length.to_le_bytes());
    file.extend(samples);
    Ok(fs::write(path, file)?)
}

/// Films something. `paint` says which color it has after so many seconds.
pub fn film(
    path: &Path,
    size: (u32, u32),
    seconds: f64,
    song: Option<&Path>,
    paint: impl Fn(f64) -> [u8; 3],
) -> Result<PathBuf> {
    let (folder, name) = (path.parent().context("no folder")?, path.file_stem());
    let name = name.context("no name")?.to_string_lossy();
    let song = song.map(|song| Songs::open(&[song.to_owned()]));
    let heard = song.transpose()?.map_or(Heard::Nothing, Heard::Songs);
    let mut video = Video::create(folder, &name, size, heard)?;
    for at in 0..(seconds * RATE as f64).round() as u32 {
        let [r, g, b] = paint(at as f64 / RATE as f64);
        video.add(|bytes, _| {
            let (pixels, _) = bytes.as_chunks_mut::<4>();
            pixels.fill([b, g, r, 255]);
        })?;
    }
    fs::rename(video.finish()?, path)?;
    Ok(path.to_owned())
}

/// A part of a movie, which has parts itself.
fn part(name: &[u8], data: &[u8]) -> Vec<u8> {
    let size = (data.len() as u32 + 8).to_be_bytes();
    [&size[..], name, data].concat()
}

/// Adds something to a movie that means nothing. Files that are too small aren't looked at.
pub fn pad(movie: &Path) -> Result<()> {
    let mut file = fs::read(movie)?;
    file.extend(part(b"free", &[0; 32 << 10]));
    Ok(fs::write(movie, file)?)
}

/// Has a movie say something about itself, in the way of iPhones, and lie on its side if
/// that's wanted.
pub fn describe(movie: &Path, says: &[(&str, &str)], turned: bool) -> Result<()> {
    let mut file = fs::read(movie)?;
    let find = |file: &[u8], name: &[u8]| file.windows(4).rposition(|four| four == name);
    let about = find(&file, b"moov").context("no movie")? - 4;
    let size = u32::from_be_bytes(file[about..about + 4].try_into()?) as usize;
    ensure!(about + size == file.len(), "something comes after that");
    if turned {
        // How its pictures are turned is after the times and the volume.
        let at = find(&file, b"tkhd").context("no track")? + 44;
        let matrix: [i32; 9] = [0, 1 << 16, 0, -(1 << 16), 0, 0, 0, 0, 1 << 30];
        let matrix = matrix.iter().flat_map(|value| value.to_be_bytes());
        file.splice(at..at + 36, matrix);
    }
    let handler = [&[0; 8][..], b"mdta", &[0; 13]].concat();
    let keys = says
        .iter()
        .flat_map(|says| part(b"mdta", says.0.as_bytes()));
    let count = (says.len() as u32).to_be_bytes();
    let keys = [&[0; 4][..], &count, &keys.collect::<Vec<u8>>()].concat();
    let values = says.iter().zip(1u32..).flat_map(|(says, number)| {
        let text = [&1u32.to_be_bytes()[..], &[0; 4], says.1.as_bytes()].concat();
        part(&number.to_be_bytes(), &part(b"data", &text))
    });
    let values: Vec<u8> = values.collect();
    let all = [
        part(b"hdlr", &handler),
        part(b"keys", &keys),
        part(b"ilst", &values),
    ];
    file.extend(part(b"meta", &all.concat()));
    let size = (file.len() - about) as u32;
    file.splice(about..about + 4, size.to_be_bytes());
    Ok(fs::write(movie, file)?)
}

/// What an iPhone writes for a Live Photo: a note by the maker, which has the identifier.
pub fn live_photo(pixels: Pixels, identifier: &str) -> Result<Vec<u8>> {
    let entry = |tag: u16, kind: u16, count: usize, value: u32| {
        let mut entry = [tag.to_be_bytes(), kind.to_be_bytes()].concat();
        entry.extend((count as u32).to_be_bytes());
        entry.extend(value.to_be_bytes());
        entry
    };
    let list = |entries: &[Vec<u8>]| {
        let count = (entries.len() as u16).to_be_bytes();
        [&count[..], &entries.concat(), &[0; 4]].concat()
    };
    // Its first entry starts after the head, and the text after the list.
    let head = b"Apple iOS\0\0\x01MM";
    let text = [identifier.as_bytes(), b"\0"].concat();
    let note = list(&[entry(0x11, 2, text.len(), head.len() as u32 + 18)]);
    let note = [&head[..], &note, &text].concat();
    // Places are counted from the "MM" in front.
    let mut exif = b"MM\0\x2a\0\0\0\x08".to_vec();
    let make = 8 + 2 + 2 * 12 + 4;
    exif.extend(list(&[
        entry(0x10f, 2, 6, make),
        entry(0x8769, 4, 1, make + 6),
    ]));
    exif.extend(b"Apple\0");
    exif.extend(list(&[entry(0x927c, 7, note.len(), make + 6 + 18)]));
    exif.extend(note);
    let exif = [b"Exif\0\0", &exif[..]].concat();
    say(media::encode(pixels, 0.92)?, &exif)
}

/// What a Pixel writes: the movie is in the same file, and only its length is told.
pub fn moving_photo(pixels: Pixels, movie: &Path) -> Result<Vec<u8>> {
    let movie = fs::read(movie)?;
    let about = format!(
        "http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF \
         xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description \
         xmlns:GCamera=\"http://ns.google.com/photos/1.0/camera/\" GCamera:MicroVideo=\"1\" \
         GCamera:MicroVideoOffset=\"{}\"/></rdf:RDF></x:xmpmeta>",
        movie.len()
    );
    Ok([say(media::encode(pixels, 0.92)?, about.as_bytes())?, movie].concat())
}

/// Adds what a photo says about itself to its start.
fn say(mut photo: Vec<u8>, about: &[u8]) -> Result<Vec<u8>> {
    let size = u16::try_from(about.len() + 2)?.to_be_bytes();
    photo.splice(2..2, [&[0xff, 0xe1][..], &size, about].concat());
    Ok(photo)
}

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
