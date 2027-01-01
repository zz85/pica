//! Reads photos with ImageIO, which knows every format a Mac or iPhone makes.
//!
//! Pictures leave here upright and in Display P3, so colors that sRGB can't
//! show survive all the way to the screen.

use crate::{
    clips, dates,
    export::{Format, Recipe, Says},
    tiles,
};
use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFData, CFDictionary, CFMutableData, CFMutableDictionary, CFNumber,
    CFRetained, CFString, CFType, CFURL, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, kCGColorSpaceDisplayP3,
};
use objc2_image_io::*;
use pica_edit::Pixels;
use std::{
    fs::File,
    io::Read,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

/// Shortest side of a thumbnail, so that its middle square fills a large cell.
pub const THUMB: u32 = 512;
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
    "jpg", "jpeg", "jpe", "png", "tif", "tiff", "webp", "gif", "avif", "bmp", "insp",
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

/// What a file is, going by its name.
pub fn kind(path: &Path) -> Option<Kind> {
    let extension = extension(path);
    let is = |list: &[&str]| list.contains(&extension.as_str());
    if is(&PREVIEWED) || is(&RAW) || is(&OTHER) {
        Some(Kind::Photo)
    } else {
        is(&VIDEO).then_some(Kind::Video)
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
        file.read_exact_at(&mut bytes, 0)?;
    } else {
        let (head, tail) = bytes.split_at_mut(END as usize);
        file.read_exact_at(head, 0)?;
        file.read_exact_at(tail, size - END)?;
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
    let pairing = autoreleasepool(|_| Original::open(photo).ok()?.pairing());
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
        file.read_exact_at(&mut head, at)?;
        let size = match u32::from_be_bytes(head[..4].try_into()?) {
            0 => end - at,
            1 => u64::from_be_bytes(head[8..].try_into()?),
            size => size.into(),
        };
        ensure!(size >= 8 && size <= end - at, "the movie is damaged");
        if &head[4..8] == b"moov" {
            ensure!(size <= 64 << 20, "the movie has too much to say");
            let mut about = vec![0; size as usize];
            file.read_exact_at(&mut about, at)?;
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
        let (tiles, thumb) = still(path, (details.width, details.height))?;
        return Ok(Reading {
            details,
            tiles,
            thumb: Some(thumb),
        });
    }
    autoreleasepool(|_| {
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
    autoreleasepool(|_| {
        let original = Original::open(path)?;
        let details = original.details()?;
        original.pictures(path, &details)
    })
}

/// Tiles and a thumbnail of a moment in a video.
fn still(video: &Path, size: (u32, u32)) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    let picture = Picture(clips::still(video, thumb_size(size))?);
    Ok((picture.tiles()?, picture.jpeg()?))
}

/// How long the longest side of a thumbnail is, for a photo of some size.
fn thumb_size((width, height): (u32, u32)) -> u32 {
    let (short, long) = (width.min(height) as u64, width.max(height) as u64);
    let longest = (THUMB as u64 * long).div_ceil(short.max(1));
    longest.min(LONGEST as u64) as u32
}

/// Makes tiles and a thumbnail from a preview that came from somewhere else.
pub fn from_preview(image: &[u8]) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    autoreleasepool(|_| {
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
}

/// Decodes a whole photo, or a smaller version if its longest side is over a limit.
pub fn open(path: &Path, longest: u32) -> Result<Opened> {
    if is_video(path) {
        let details = clips::about(path)?.details;
        return Ok(Opened {
            pixels: Picture(clips::still(path, longest)?).pixels()?,
            full: (details.width, details.height),
            original: true,
        });
    }
    autoreleasepool(|_| {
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
        })
    })
}

/// Decodes a thumbnail that was made here.
pub fn open_thumb(jpeg: &[u8]) -> Result<Pixels> {
    autoreleasepool(|_| Original::from_bytes(jpeg)?.whole()?.pixels())
}

/// Decodes a picture that came from somewhere else.
pub fn open_picture(image: &[u8], longest: u32) -> Result<Pixels> {
    autoreleasepool(|_| {
        let picture = Original::from_bytes(image)?.smaller(longest, Decode::Photo);
        picture.context("the picture is damaged")?.pixels()
    })
}

/// Width and height, without decoding it.
pub fn dimensions(image: &[u8]) -> Option<(u32, u32)> {
    let details = autoreleasepool(|_| Original::from_bytes(image)?.details()).ok()?;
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
    autoreleasepool(|_| Original::from_bytes(jpeg)?.whole()?.tiles())
}

/// Makes tiles and a thumbnail from a picture of that size.
pub fn from_pixels(pixels: Pixels) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    autoreleasepool(|_| {
        let picture = Picture::from_pixels(pixels)?;
        Ok((picture.tiles()?, picture.jpeg()?))
    })
}

/// Encodes a picture for other programs, with as much of what the original's
/// metadata says as the recipe wants.
pub fn export(pixels: Pixels, original: &Path, recipe: &Recipe) -> Result<Vec<u8>> {
    autoreleasepool(|_| {
        let picture = Picture::from_pixels(pixels)?;
        let encode = |says: Option<&CFDictionary>| {
            picture.encode(recipe.format, recipe.quality.value(), says)
        };
        if recipe.says == Says::Nothing {
            return encode(None);
        }
        let original = Original::open(original)?;
        // SAFETY: ImageIO returns a dictionary with string keys.
        let all = unsafe { original.0.properties_at_index(original.index(), None) };
        match all {
            Some(all) if recipe.says == Says::NoPlace => {
                let left = without_place(&all)?;
                encode(Some(&left))
            }
            all => encode(all.as_deref()),
        }
    })
}

/// What a photo's metadata says, but not where it was taken.
fn without_place(all: &CFDictionary) -> Result<CFRetained<CFMutableDictionary>> {
    // SAFETY: the keys are constants set up by the framework, and the values are
    // retained by the dictionaries they're in.
    unsafe {
        let copy = |of: &CFDictionary| {
            CFMutableDictionary::new_copy(None, 0, Some(of)).context("out of memory")
        };
        let remove = |from: &CFMutableDictionary, key: &CFString| {
            CFMutableDictionary::remove_value(Some(from), (&raw const *key).cast());
        };
        let left = copy(all)?;
        remove(&left, kCGImagePropertyGPSDictionary);
        let all: &Properties = &*(&raw const *all).cast();
        let words = all.get(kCGImagePropertyIPTCDictionary);
        if let Some(words) = words.and_then(|words| words.downcast::<CFDictionary>().ok()) {
            let words = copy(&words)?;
            for key in [
                kCGImagePropertyIPTCCity,
                kCGImagePropertyIPTCSubLocation,
                kCGImagePropertyIPTCProvinceState,
                kCGImagePropertyIPTCCountryPrimaryLocationCode,
                kCGImagePropertyIPTCCountryPrimaryLocationName,
                kCGImagePropertyIPTCContentLocationCode,
                kCGImagePropertyIPTCContentLocationName,
            ] {
                remove(&words, key);
            }
            let key = &raw const *kCGImagePropertyIPTCDictionary;
            let words = &raw const *words;
            CFMutableDictionary::set_value(Some(&left), key.cast(), words.cast());
        }
        Ok(left)
    }
}

/// Makes a JPEG that says nothing but what it looks like.
pub fn encode(pixels: Pixels) -> Result<Vec<u8>> {
    autoreleasepool(|_| Picture::from_pixels(pixels)?.encode(Format::Jpeg, 0.92, None))
}

enum Decode {
    /// Only the preview stored in the file.
    Embedded,
    /// The preview if there is one, otherwise the photo.
    Either,
    Photo,
}

type Properties = CFDictionary<CFString, CFType>;

struct Original(CFRetained<CGImageSource>);

// SAFETY, for every ImageIO key below: they are constants set up by the framework.
impl Original {
    fn open(path: &Path) -> Result<Self> {
        // ImageIO only says "no", so find out why while we still can.
        File::open(path)?;
        let url = CFURL::from_file_path(path).context("bad path")?;
        let options = CFDictionary::from_slices(
            &[unsafe { kCGImageSourceShouldCache }],
            &[CFBoolean::new(false)],
        );
        // SAFETY: the options have the types ImageIO documents.
        let source = unsafe { CGImageSource::with_url(&url, Some(options.as_opaque())) };
        let source = source.context("not an image")?;
        ensure!(unsafe { source.count() } > 0, "no picture inside");
        Ok(Self(source))
    }

    fn from_bytes(image: &[u8]) -> Result<Self> {
        let data = CFData::from_bytes(image);
        // SAFETY: no options, and ImageIO keeps the data for as long as it needs.
        let source = unsafe { CGImageSource::with_data(&data, None) };
        Ok(Self(source.context("not an image")?))
    }

    fn index(&self) -> usize {
        unsafe { self.0.primary_image_index() }
    }

    /// What a Live Photo has in common with its clip.
    fn pairing(&self) -> Option<String> {
        // SAFETY: ImageIO returns dictionaries with string keys.
        unsafe {
            let all = self.0.properties_at_index(self.index(), None)?;
            let all: CFRetained<Properties> = CFRetained::cast_unchecked(all);
            let apple = all.get(kCGImagePropertyMakerAppleDictionary)?;
            let apple = apple.downcast::<CFDictionary>().ok()?;
            let apple: CFRetained<Properties> = CFRetained::cast_unchecked(apple);
            let text = apple.get(&CFString::from_static_str("17"))?;
            let text = text.downcast::<CFString>().ok()?.to_string();
            (text.len() >= 16).then_some(text)
        }
    }

    fn details(&self) -> Result<Details> {
        // SAFETY: ImageIO returns a dictionary with string keys.
        let all: CFRetained<Properties> = unsafe {
            let all = self.0.properties_at_index(self.index(), None);
            CFRetained::cast_unchecked(all.context("the picture is damaged")?)
        };
        let group = |key: &CFString| -> Option<CFRetained<Properties>> {
            let group = all.get(key)?.downcast::<CFDictionary>().ok()?;
            // SAFETY: as above.
            Some(unsafe { CFRetained::cast_unchecked(group) })
        };
        let text = |from: &Option<CFRetained<Properties>>, key: &CFString| {
            let value = from.as_ref()?.get(key)?.downcast::<CFString>().ok()?;
            let value = value.to_string().trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        let number = |from: &Option<CFRetained<Properties>>, key: &CFString| {
            let value = from.as_ref()?.get(key)?.downcast::<CFNumber>().ok()?;
            value.as_f64().filter(|n| n.is_finite())
        };
        unsafe {
            let top = Some(all.clone());
            let (exif, tiff, gps) = (
                group(kCGImagePropertyExifDictionary),
                group(kCGImagePropertyTIFFDictionary),
                group(kCGImagePropertyGPSDictionary),
            );
            let size = |key| number(&top, key).filter(|&n| n >= 1.0).map(|n| n as u32);
            let (mut width, mut height) = (
                size(kCGImagePropertyPixelWidth).context("no width")?,
                size(kCGImagePropertyPixelHeight).context("no height")?,
            );
            if number(&top, kCGImagePropertyOrientation).is_some_and(|o| o >= 5.0) {
                (width, height) = (height, width);
            }

            let mut taken = None;
            let mut zone = None;
            for (date, fraction, offset) in [
                (
                    kCGImagePropertyExifDateTimeOriginal,
                    kCGImagePropertyExifSubsecTimeOriginal,
                    kCGImagePropertyExifOffsetTimeOriginal,
                ),
                (
                    kCGImagePropertyExifDateTimeDigitized,
                    kCGImagePropertyExifSubsecTimeDigitized,
                    kCGImagePropertyExifOffsetTimeDigitized,
                ),
            ] {
                let fraction = text(&exif, fraction);
                taken = text(&exif, date).and_then(|d| dates::from_exif(&d, fraction.as_deref()));
                if taken.is_some() {
                    zone = text(&exif, offset).and_then(|z| dates::zone(&z));
                    break;
                }
            }

            let camera = camera(
                text(&tiff, kCGImagePropertyTIFFMake),
                text(&tiff, kCGImagePropertyTIFFModel),
            );
            let place = |value, side, negative: &str, limit: f64| {
                let sign = if text(&gps, side).as_deref() == Some(negative) {
                    -1.0
                } else {
                    1.0
                };
                number(&gps, value)
                    .map(|n| n * sign)
                    .filter(|n| n.abs() <= limit)
            };
            let latitude = place(
                kCGImagePropertyGPSLatitude,
                kCGImagePropertyGPSLatitudeRef,
                "S",
                90.0,
            );
            let longitude = place(
                kCGImagePropertyGPSLongitude,
                kCGImagePropertyGPSLongitudeRef,
                "W",
                180.0,
            );
            let iso = exif.as_ref().and_then(|exif| {
                let list = exif.get(kCGImagePropertyExifISOSpeedRatings)?;
                let list = list.downcast::<CFArray>().ok()?;
                // SAFETY: a list of numbers, by ImageIO's documentation.
                let list: CFRetained<CFArray<CFNumber>> = CFRetained::cast_unchecked(list);
                list.get(0)?.as_i64()
            });
            Ok(Details {
                width,
                height,
                taken,
                zone,
                camera,
                lens: text(&exif, kCGImagePropertyExifLensModel),
                // One without the other is no place at all.
                latitude: longitude.and(latitude),
                longitude: latitude.and(longitude),
                exposure: number(&exif, kCGImagePropertyExifExposureTime),
                aperture: number(&exif, kCGImagePropertyExifFNumber),
                iso,
                focal_length: number(&exif, kCGImagePropertyExifFocalLength),
                seconds: None,
            })
        }
    }

    fn thumbnail(&self, details: &Details, decode: Decode) -> Option<Picture> {
        self.smaller(thumb_size((details.width, details.height)), decode)
    }

    /// The whole picture, the way it's stored: maybe on its side.
    fn whole(&self) -> Result<Picture> {
        // SAFETY: no options.
        let image = unsafe { self.0.image_at_index(self.index(), None) };
        Ok(Picture(image.context("the picture is damaged")?))
    }

    /// An upright picture that isn't larger than this on either side.
    fn smaller(&self, longest: u32, decode: Decode) -> Option<Picture> {
        let longest = CFNumber::new_i64(longest as i64);
        let yes: &CFType = CFBoolean::new(true);
        // SAFETY: the options have the types ImageIO documents.
        let image = unsafe {
            let mut keys = vec![
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceShouldCacheImmediately,
                kCGImageSourceThumbnailMaxPixelSize,
            ];
            let mut values: Vec<&CFType> = vec![yes, yes, &longest];
            match decode {
                Decode::Embedded => {}
                Decode::Either => {
                    keys.push(kCGImageSourceCreateThumbnailFromImageIfAbsent);
                    values.push(yes);
                }
                Decode::Photo => {
                    keys.push(kCGImageSourceCreateThumbnailFromImageAlways);
                    values.push(yes);
                }
            }
            let options = CFDictionary::from_slices(&keys, &values);
            self.0
                .thumbnail_at_index(self.index(), Some(options.as_opaque()))
        };
        image.map(Picture)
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

struct Picture(CFRetained<CGImage>);

impl Picture {
    fn size(&self) -> (usize, usize) {
        let image = Some(&*self.0);
        (CGImage::width(image), CGImage::height(image))
    }

    fn short_side(&self) -> usize {
        let (width, height) = self.size();
        width.min(height)
    }

    /// Draws into a new Display P3 bitmap, with the picture covering all of it.
    fn draw(&self, width: usize, height: usize) -> Result<(Vec<u8>, CFRetained<CGImage>)> {
        let (from_width, from_height) = self.size();
        let scale = (width as f64 / from_width as f64).max(height as f64 / from_height as f64);
        let size = CGSize::new(from_width as f64 * scale, from_height as f64 * scale);
        let corner = CGPoint::new(
            (width as f64 - size.width) / 2.0,
            (height as f64 - size.height) / 2.0,
        );
        let mut pixels = vec![0u8; width * height * 4];
        // SAFETY: `pixels` has the size described here and outlives the context.
        // The image made from the context is a copy.
        let image = unsafe {
            let context = bitmap(pixels.as_mut_ptr(), width, height)?;
            CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
            CGContext::draw_image(Some(&context), CGRect::new(corner, size), Some(&self.0));
            CGBitmapContextCreateImage(Some(&context)).context("out of memory")?
        };
        Ok((pixels, image))
    }

    fn from_pixels(mut pixels: Pixels) -> Result<Self> {
        let (width, height) = (pixels.width as usize, pixels.height as usize);
        ensure!(pixels.rgba.len() == width * height * 4, "bad picture size");
        // SAFETY: `pixels` has the size described here and outlives the context.
        // The image made from the context is a copy.
        unsafe {
            let context = bitmap(pixels.rgba.as_mut_ptr(), width, height)?;
            let image = CGBitmapContextCreateImage(Some(&context));
            Ok(Self(image.context("out of memory")?))
        }
    }

    fn pixels(&self) -> Result<Pixels> {
        let (width, height) = self.size();
        let (rgba, _) = self.draw(width, height)?;
        Ok(Pixels {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }

    fn tiles(&self) -> Result<[Vec<u8>; 3]> {
        // The last halving is done in linear light, which keeps small bright
        // details from going dark.
        let size = tiles::SIZES[2] as usize * 2;
        let (mut pixels, _) = self.draw(size, size)?;
        // The unused fourth channel comes back as anything.
        pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        Ok(tiles::encode(&tiles::halve(&pixels, size)))
    }

    fn jpeg(&self) -> Result<Vec<u8>> {
        let (width, height) = self.size();
        let (_, image) = self.draw(width, height)?;
        Self(image).encode(Format::Jpeg, 0.65, None)
    }

    /// Encodes as a file. Metadata may be that of the original, whose size and
    /// orientation are replaced.
    fn encode(
        &self,
        format: Format,
        quality: f64,
        metadata: Option<&CFDictionary>,
    ) -> Result<Vec<u8>> {
        let quality = CFNumber::new_f64(quality);
        let upright = CFNumber::new_i32(1);
        // SAFETY: the options have the types ImageIO documents, and are retained
        // by the dictionary.
        unsafe {
            let none = CFDictionary::<CFString, CFType>::empty();
            let metadata = metadata.unwrap_or(none.as_opaque());
            let options =
                CFMutableDictionary::new_copy(None, 0, Some(metadata)).context("out of memory")?;
            let set = |key: &CFString, value: &CFNumber| {
                let (key, value) = (&raw const *key, &raw const *value);
                CFMutableDictionary::set_value(Some(&options), key.cast(), value.cast());
            };
            set(kCGImageDestinationLossyCompressionQuality, &quality);
            set(kCGImagePropertyOrientation, &upright);
            let data = CFMutableData::new(None, 0).context("out of memory")?;
            let kind = CFString::from_static_str(format.kind());
            let failed = || format!("can't write a {}", format.name());
            let out = CGImageDestination::with_data(&data, &kind, 1, None).with_context(failed)?;
            out.add_image(&self.0, Some(&options));
            ensure!(out.finalize(), failed());
            Ok(data.to_vec())
        }
    }
}

/// A Display P3 bitmap to draw into.
///
/// SAFETY: `pixels` must have room for four bytes per pixel, and stay valid for
/// as long as the context.
unsafe fn bitmap(pixels: *mut u8, width: usize, height: usize) -> Result<CFRetained<CGContext>> {
    unsafe {
        let space = CGColorSpace::with_name(Some(kCGColorSpaceDisplayP3));
        CGBitmapContextCreate(
            pixels.cast(),
            width,
            height,
            8,
            width * 4,
            space.as_deref(),
            CGImageAlphaInfo::NoneSkipLast.0,
        )
        .context("can't draw at this size")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
