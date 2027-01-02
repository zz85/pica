//! Reads and writes photos.
//!
//! Pictures leave here upright and in Display P3, so colors that sRGB can't
//! show survive all the way to the screen.

#[cfg_attr(target_os = "macos", path = "media/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "media/other.rs")]
mod codec;
#[cfg(all(test, target_os = "macos"))]
mod compared;
#[cfg(any(test, not(target_os = "macos")))]
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "a Mac has ImageIO"))]
mod develop;
#[cfg(any(test, not(target_os = "macos")))]
mod exif;
#[cfg(any(test, not(target_os = "macos")))]
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "a Mac has ImageIO"))]
mod heif;
/// Tests on a Mac compare it with ImageIO.
#[cfg(all(test, target_os = "macos"))]
#[path = "media/other.rs"]
#[allow(dead_code, reason = "not all of it is compared")]
mod portable;
#[cfg(any(test, not(target_os = "macos")))]
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "a Mac has ImageIO"))]
mod raw;
#[cfg(any(test, not(target_os = "macos")))]
#[cfg_attr(
    target_os = "macos",
    allow(dead_code, reason = "a Mac does that by itself")
)]
mod screen;

use crate::{
    clips,
    export::{Format, Recipe, Says},
    system::{HAS_VIDEOS, read_at},
    tiles,
};
use anyhow::{Context, Result, ensure};
use codec::{Original, tidy};
pub use codec::{Picture, get_ready, writes_heic};
use pica_edit::{Pixels, Scene};
#[cfg(not(target_os = "macos"))]
pub use screen::colors_of;
use std::{
    fmt,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Shortest side of a thumbnail, so that its middle square fills a large cell.
pub const THUMB: u32 = 512;
/// What a video looks like that can't be read, like a photo that isn't there yet.
const BLANK: u8 = 0x2a;
/// Longest side, for panoramas.
pub const LONGEST: u32 = 2048;

/// Formats whose full picture is slow to decode, but which carry a preview.
const PREVIEWED: [&str; 3] = ["heic", "heif", "hif"];
/// Undeveloped sensor data. Shown as the JPEG the camera put inside.
const RAW: [&str; 10] = [
    "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "pef", "srw",
];
/// The last is what an Insta360 calls its JPEGs.
const OTHER: [&str; 11] = [
    "jpg", "jpeg", "jpe", "png", "tif", "tiff", "webp", "gif", "bmp", "avif", "insp",
];
const VIDEO: [&str; 8] = ["mov", "mp4", "m4v", "qt", "3gp", "avi", "mts", "m2ts"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Photo,
    Video,
}

fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_ascii_lowercase()
}

/// Whether a file has undeveloped sensor data in it, going by its name.
pub fn is_raw(path: &Path) -> bool {
    RAW.contains(&extension(path).as_str())
}

/// Whether a file is a video, going by its name.
pub fn is_video(path: &Path) -> bool {
    kind(path) == Some(Kind::Video)
}

/// The same where videos can't be played, so that they're nothing that can be shown.
pub fn is_called_video(path: &Path) -> bool {
    VIDEO.contains(&extension(path).as_str())
}

/// What a file is, going by its name. None if it's nothing that can be shown here.
pub fn kind(path: &Path) -> Option<Kind> {
    let extension = extension(path);
    let is = |list: &[&str]| list.contains(&extension.as_str());
    if is(&PREVIEWED) || is(&OTHER) || is(&RAW) {
        Some(Kind::Photo)
    } else {
        (HAS_VIDEOS && is_called_video(path)).then_some(Kind::Video)
    }
}

/// Tells pictures apart without reading all of them.
///
/// Hashes the size and both ends of the file: metadata sits at the start, image
/// data at the end. Compare whole files before deleting anything because of it.
pub fn identity(path: &Path) -> Result<[u8; 16]> {
    const END: u64 = 65536;
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut hash = blake3::Hasher::new();
    hash.update(&size.to_le_bytes());
    let mut bytes = vec![0; size.min(2 * END) as usize];
    if size <= 2 * END {
        read_at(&file, &mut bytes, 0)?;
    } else {
        let (head, tail) = bytes.split_at_mut(END as usize);
        read_at(&file, head, 0)?;
        read_at(&file, tail, size - END)?;
    }
    hash.update(&bytes);
    Ok(hash.finalize().as_bytes()[..16].try_into()?)
}

/// Checksums of the whole file, one of each kind that cloud libraries use.
pub fn digests(path: &Path) -> Result<[pica_cloud::Digest; 2]> {
    use md5::{Digest, Md5};
    let (mut md5, mut sha1) = (Md5::new(), sha1::Sha1::new());
    let mut file = File::open(path)?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok([
                pica_cloud::Digest::Md5(md5.finalize().into()),
                pica_cloud::Digest::Sha1(sha1.finalize().into()),
            ]);
        }
        md5.update(&buffer[..read]);
        sha1.update(&buffer[..read]);
    }
}

/// The moving part of a Live Photo, which is a file next to it with the same
/// name. Apple gives both the same identifier.
pub fn clip_of(photo: &Path) -> Option<PathBuf> {
    let ends = ["mov", "MOV", "mp4", "MP4"].into_iter();
    let mut named = ends.map(|end| photo.with_extension(end));
    let clip = named.find(|clip| clip.is_file())?;
    are_pair(photo, &clip).then_some(clip)
}

/// Whether a video is the moving part of a photo.
pub fn are_pair(photo: &Path, clip: &Path) -> bool {
    let pairing = tidy(|| Original::open(photo).ok()?.pairing());
    let Some((pairing, about)) = pairing.zip(about_movie(clip).ok()) else {
        return false;
    };
    let mut places = about.windows(pairing.len());
    places.any(|place| place.eq_ignore_ascii_case(pairing.as_bytes()))
}

/// The part of a movie that describes it. The rest is what can be seen and heard.
fn about_movie(path: &Path) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    let end = file.metadata()?.len();
    let mut at = 0;
    while at + 16 <= end {
        let mut head = [0; 16];
        read_at(&file, &mut head, at)?;
        let size = match u32::from_be_bytes(head[..4].try_into()?) {
            0 => end - at,
            1 => u64::from_be_bytes(head[8..].try_into()?),
            size => size.into(),
        };
        ensure!(size >= 8 && size <= end - at, "the movie is damaged");
        if &head[4..8] == b"moov" {
            ensure!(size <= 64 << 20, "the movie has too much to say");
            let mut about = vec![0; size as usize];
            read_at(&file, &mut about, at)?;
            return Ok(about);
        }
        at += size;
    }
    anyhow::bail!("this isn't a movie")
}

/// What a photo's metadata says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// Size when upright.
    pub width: u32,
    pub height: u32,
    pub taken: Option<i64>,
    /// Minutes ahead of UTC.
    pub zone: Option<i32>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub exposure: Option<f64>,
    pub aperture: Option<f64>,
    pub iso: Option<i64>,
    pub focal_length: Option<f64>,
    /// How long it is, if it's a video. Zero if that's not known.
    pub seconds: Option<f64>,
}

/// What to call a camera.
pub fn camera(make: Option<String>, model: Option<String>) -> Option<String> {
    let (Some(make), Some(model)) = (&make, &model) else {
        return model.or(make);
    };
    // Many models already start with the maker's name.
    let first = make.split(' ').next().unwrap_or(make).to_lowercase();
    let named = make == "Apple" || model.to_lowercase().starts_with(&first);
    Some(match named {
        true => model.clone(),
        false => format!("{make} {model}"),
    })
}

/// Everything the first import pass gets out of a file.
pub struct Reading {
    pub details: Details,
    pub tiles: [Vec<u8>; 3],
    /// Missing when only the embedded preview was read.
    pub thumb: Option<Vec<u8>>,
}

/// Reads a photo as fast as its format allows.
pub fn read(path: &Path) -> Result<Reading> {
    if is_video(path) {
        let details = clips::about(path)?.details;
        let size = (details.width, details.height);
        let (tiles, thumb) = match still(path, size) {
            Ok((tiles, thumb)) => (tiles, Some(thumb)),
            Err(error) => {
                let side = tiles::SIZES[2];
                let blank = blank(&error, (side, side)).ok_or(error)?;
                // So that there's another try each time that it's on screen.
                (Picture::from_pixels(blank)?.tiles()?, None)
            }
        };
        return Ok(Reading {
            details,
            tiles,
            thumb,
        });
    }
    tidy(|| {
        let original = Original::open(path)?;
        let details = original.details()?;
        let preview = PREVIEWED.contains(&extension(path).as_str());
        // Tiles are 64 px, so anything smaller than twice that looks soft.
        if let Some(small) = preview
            .then(|| original.thumbnail(&details, Decode::Embedded))
            .flatten()
            .filter(|p| p.short_side() >= 2 * tiles::SIZES[2] as usize)
        {
            return Ok(Reading {
                tiles: small.tiles()?,
                details,
                thumb: None,
            });
        }
        let (tiles, thumb) = original.pictures(path, &details)?;
        Ok(Reading {
            details,
            tiles,
            thumb: Some(thumb),
        })
    })
}

/// Decodes the photo itself: tiles and a sharp thumbnail.
pub fn sharpen(path: &Path) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    if is_video(path) {
        let details = clips::about(path)?.details;
        return still(path, (details.width, details.height));
    }
    tidy(|| {
        let original = Original::open(path)?;
        let details = original.details()?;
        original.pictures(path, &details)
    })
}

/// Tiles and a thumbnail of a moment in a video.
fn still(video: &Path, size: (u32, u32)) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    let picture = clips::still(video, thumb_size(size))?;
    Ok((picture.tiles()?, picture.jpeg()?))
}

/// Nothing is wrong with a video, but the system doesn't know its format. Says what to do
/// about that.
#[derive(Debug)]
pub struct Unknown(pub String);

impl fmt::Display for Unknown {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unknown {}

/// What stands for a video in a format that the system doesn't know. The list should be
/// complete, and another app may play it. Any other error is still one.
fn blank(error: &anyhow::Error, (width, height): (u32, u32)) -> Option<Pixels> {
    let grey = |_, _| [BLANK; 3];
    error
        .is::<Unknown>()
        .then(|| Pixels::from_fn(width, height, grey))
}

/// How long the longest side of a thumbnail is, for a photo of some size.
fn thumb_size((width, height): (u32, u32)) -> u32 {
    let (short, long) = (width.min(height) as u64, width.max(height) as u64);
    let longest = (THUMB as u64 * long).div_ceil(short.max(1));
    longest.min(LONGEST as u64) as u32
}

/// Makes tiles and a thumbnail from a preview that came from somewhere else.
pub fn from_preview(image: &[u8]) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    tidy(|| {
        let original = Original::from_bytes(image)?;
        original.pictures(Path::new(""), &original.details()?)
    })
}

/// A photo to look at closely.
pub struct Opened {
    pub pixels: Pixels,
    /// Size of the photo, which `pixels` may be a smaller version of.
    pub full: (u32, u32),
    /// Whether this is the photo itself, rather than just a thumbnail.
    pub original: bool,
    /// If `pixels` are from a larger version that was made of the photo, what the photo has
    /// by itself. None if that isn't at hand.
    pub own: Option<Pixels>,
    /// How near everything in it is, if its edit needs that.
    pub scene: Option<Arc<Scene>>,
}

/// Decodes a whole photo, or a smaller version if its longest side is over a limit.
pub fn open(path: &Path, longest: u32) -> Result<Opened> {
    if is_video(path) {
        let details = clips::about(path)?.details;
        let pixels = clips::still(path, longest).and_then(|picture| picture.pixels());
        let pixels = pixels.or_else(|error| {
            let scale = longest as f64 / details.width.max(details.height).max(1) as f64;
            let side = |side: u32| ((side as f64 * scale.min(1.0)) as u32).max(1);
            blank(&error, (side(details.width), side(details.height))).ok_or(error)
        });
        return Ok(Opened {
            pixels: pixels?,
            full: (details.width, details.height),
            original: true,
            own: None,
            scene: None,
        });
    }
    tidy(|| {
        let original = Original::open(path)?;
        let details = original.details()?;
        // The JPEG inside sensor data is what the photo has looked like so far.
        let preview = is_raw(path);
        let decode = if preview {
            Decode::Either
        } else {
            Decode::Photo
        };
        let size = details.width.max(details.height).min(longest);
        let picture = original.smaller(size, decode);
        Ok(Opened {
            pixels: picture.context("the picture is damaged")?.pixels()?,
            full: (details.width, details.height),
            original: true,
            own: None,
            scene: None,
        })
    })
}

/// Decodes a thumbnail that was made here.
pub fn open_thumb(jpeg: &[u8]) -> Result<Pixels> {
    tidy(|| Original::from_bytes(jpeg)?.whole()?.pixels())
}

/// Decodes a picture that came from somewhere else.
pub fn open_picture(image: &[u8], longest: u32) -> Result<Pixels> {
    tidy(|| {
        let picture = Original::from_bytes(image)?.smaller(longest, Decode::Photo);
        picture.context("the picture is damaged")?.pixels()
    })
}

/// Width and height, without decoding it.
pub fn dimensions(image: &[u8]) -> Option<(u32, u32)> {
    let details = tidy(|| Original::from_bytes(image)?.details()).ok()?;
    let known = details.width > 0 && details.height > 0;
    known.then_some((details.width, details.height))
}

/// Width divided by height.
pub fn shape(image: &[u8]) -> Option<f32> {
    let (width, height) = dimensions(image)?;
    Some(width as f32 / height as f32)
}

/// Makes tiles from a thumbnail that was made here.
pub fn tiles_of_thumb(jpeg: &[u8]) -> Result<[Vec<u8>; 3]> {
    tidy(|| Original::from_bytes(jpeg)?.whole()?.tiles())
}

/// Makes tiles and a thumbnail from a picture of that size.
pub fn from_pixels(pixels: Pixels) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    tidy(|| {
        let picture = Picture::from_pixels(pixels)?;
        Ok((picture.tiles()?, picture.jpeg()?))
    })
}

/// Encodes a picture for other programs, with as much of what the original's
/// metadata says as the recipe wants.
pub fn export(pixels: Pixels, original: &Path, recipe: &Recipe) -> Result<Vec<u8>> {
    tidy(|| {
        let picture = Picture::from_pixels(pixels)?;
        let says = match recipe.says {
            Says::Nothing => None,
            says => Original::open(original)?.says(says)?,
        };
        picture.encode(recipe.format, recipe.quality.value(), says.as_ref())
    })
}

/// Makes a JPEG that says nothing but what it looks like.
pub fn encode(pixels: Pixels, quality: f64) -> Result<Vec<u8>> {
    tidy(|| Picture::from_pixels(pixels)?.encode(Format::Jpeg, quality, None))
}

enum Decode {
    /// Only the preview stored in the file.
    Embedded,
    /// The preview if there is one, otherwise the photo.
    Either,
    Photo,
}

impl Original {
    fn thumbnail(&self, details: &Details, decode: Decode) -> Option<Picture> {
        self.smaller(thumb_size((details.width, details.height)), decode)
    }

    fn pictures(&self, path: &Path, details: &Details) -> Result<([Vec<u8>; 3], Vec<u8>)> {
        let decode = if is_raw(path) {
            Decode::Either
        } else {
            Decode::Photo
        };
        let picture = self
            .thumbnail(details, decode)
            .context("the picture is damaged")?;
        Ok((picture.tiles()?, picture.jpeg()?))
    }
}

impl Picture {
    fn short_side(&self) -> usize {
        let (width, height) = self.size();
        width.min(height)
    }

    fn tiles(&self) -> Result<[Vec<u8>; 3]> {
        // The last halving is done in linear light, which keeps small bright
        // details from going dark.
        let size = tiles::SIZES[2] * 2;
        let mut pixels = self.cover(size, size)?;
        // The unused fourth channel comes back as anything.
        pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        Ok(tiles::encode(&tiles::halve(&pixels, size as usize)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use crate::watch::live_photo;
    use image::{ImageEncoder as _, Rgb, RgbImage, codecs::jpeg::JpegEncoder};

    fn jpeg(
        width: u32,
        height: u32,
        exif: Option<&[u8]>,
        color: impl Fn(u32, u32) -> Rgb<u8>,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut out, 95);
        if let Some(exif) = exif {
            encoder.set_exif_metadata(exif.to_vec()).unwrap();
        }
        encoder
            .encode_image(&RgbImage::from_fn(width, height, color))
            .unwrap();
        out
    }

    #[test]
    fn colors_are_converted_to_display_p3() {
        let green = jpeg(700, 600, None, |_, _| Rgb([0, 255, 0]));
        let (_, thumb) = from_preview(&green).unwrap();
        let picture = image::load_from_memory(&thumb).unwrap().to_rgb8();
        assert!(picture.width() == 598 && (512..=513).contains(&picture.height()));
        // What sRGB's green is called in Display P3.
        let [r, g, b] = picture.get_pixel(300, 256).0;
        for (got, want) in [(r, 117), (g, 251), (b, 76)] {
            assert!(got.abs_diff(want) <= 4, "{r} {g} {b}");
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_live_photo_finds_its_own_clip() {
        let folder = std::env::temp_dir().join(format!("pica-live-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (photo, clip) = (folder.join("IMG_1.jpg"), folder.join("IMG_1.MOV"));
        let identifier = "0A1B2C3D-1111-2222-3333-444455556666";
        let still = Pixels::from_fn(64, 48, |_, _| [90; 3]);
        std::fs::write(&photo, live_photo(still, identifier).unwrap()).unwrap();
        assert_eq!(clip_of(&photo), None);
        let movie = |about: &str| {
            let part = |name: &[u8], data: &[u8]| {
                let size = (data.len() as u32 + 8).to_be_bytes();
                [&size[..], name, data].concat()
            };
            let parts = [part(b"mdat", &[7; 500]), part(b"moov", about.as_bytes())];
            [part(b"ftyp", b"qt  "), parts.concat()].concat()
        };
        std::fs::write(&clip, movie(&format!("identifier {identifier}!"))).unwrap();
        let found = clip_of(&photo).unwrap();
        assert!(found.canonicalize().unwrap() == clip.canonicalize().unwrap());
        // Another one that happens to be called the same.
        std::fs::write(&clip, movie("identifier 9A1B2C3D-1111-2222")).unwrap();
        assert_eq!(clip_of(&photo), None);
        std::fs::write(&clip, b"not a movie, but long enough to be one").unwrap();
        assert_eq!(clip_of(&photo), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn photos_are_turned_upright() {
        // Orientation 6: the camera was held upright, so the top is at the left.
        let exif = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
        let sideways = jpeg(900, 600, Some(exif), |x, _| {
            Rgb([if x < 450 { 230 } else { 20 }; 3])
        });
        let path = std::env::temp_dir().join(format!("pica-upright-{}.jpg", std::process::id()));
        std::fs::write(&path, sideways).unwrap();
        let reading = read(&path).unwrap();
        assert_eq!((reading.details.width, reading.details.height), (600, 900));
        let thumb = image::load_from_memory(&reading.thumb.unwrap())
            .unwrap()
            .to_rgb8();
        assert_eq!((thumb.width(), thumb.height()), (512, 768));
        assert!(thumb.get_pixel(256, 60)[0] > 200 && thumb.get_pixel(256, 700)[0] < 50);

        let first = identity(&path).unwrap();
        assert_eq!(first, identity(&path).unwrap());
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, bytes).unwrap();
        assert_ne!(first, identity(&path).unwrap());
        std::fs::write(&path, b"not a photo").unwrap();
        assert!(read(&path).is_err() && sharpen(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
