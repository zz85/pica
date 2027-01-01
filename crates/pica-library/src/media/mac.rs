//! Reads and writes pictures with ImageIO, which knows every format a Mac or iPhone makes.

use super::{Decode, Details, camera};
use crate::{
    dates,
    export::{Format, Says},
};
use anyhow::{Context, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFData, CFDictionary, CFMutableData, CFMutableDictionary, CFNumber,
    CFRetained, CFString, CFType, CFURL, CGPoint, CGRect, CGSize, Type as _,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality, kCGColorSpaceDisplayP3,
};
use objc2_image_io::*;
use pica_edit::Pixels;
use std::{fs::File, path::Path};

/// Whether every format in the lists can be read.
pub const READS_ALL: bool = true;
/// Whether pictures can also be written as HEIC.
pub const WRITES_HEIC: bool = true;

/// Gives back at its end what the system's own parts set aside for what's done.
pub fn tidy<T>(what: impl FnOnce() -> T) -> T {
    autoreleasepool(|_| what())
}

/// What's said about a photo in a file.
pub struct Metadata(CFRetained<CFDictionary>);

impl From<CFRetained<CGImage>> for Picture {
    fn from(image: CFRetained<CGImage>) -> Self {
        Self(image)
    }
}

type Properties = CFDictionary<CFString, CFType>;

pub struct Original(CFRetained<CGImageSource>);

// SAFETY, for every ImageIO key below: they are constants set up by the framework.
impl Original {
    pub fn open(path: &Path) -> Result<Self> {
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

    pub fn from_bytes(image: &[u8]) -> Result<Self> {
        let data = CFData::from_bytes(image);
        // SAFETY: no options, and ImageIO keeps the data for as long as it needs.
        let source = unsafe { CGImageSource::with_data(&data, None) };
        Ok(Self(source.context("not an image")?))
    }

    fn index(&self) -> usize {
        unsafe { self.0.primary_image_index() }
    }

    /// What a Live Photo has in common with its clip.
    pub fn pairing(&self) -> Option<String> {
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

    pub fn details(&self) -> Result<Details> {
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

    /// The whole picture, the way it's stored: maybe on its side.
    pub fn whole(&self) -> Result<Picture> {
        // SAFETY: no options.
        let image = unsafe { self.0.image_at_index(self.index(), None) };
        Ok(Picture(image.context("the picture is damaged")?))
    }

    /// An upright picture that isn't larger than this on either side.
    pub fn smaller(&self, longest: u32, decode: Decode) -> Option<Picture> {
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

    /// What a copy of it should say.
    pub fn says(&self, says: Says) -> Result<Option<Metadata>> {
        // SAFETY: ImageIO returns a dictionary with string keys.
        let all = || unsafe { self.0.properties_at_index(self.index(), None) };
        Ok(match says {
            Says::Nothing => None,
            Says::Everything => all().map(Metadata),
            Says::NoPlace => match all() {
                Some(all) => Some(without_place(&all)?),
                None => None,
            },
        })
    }
}

pub struct Picture(CFRetained<CGImage>);

impl Picture {
    pub fn size(&self) -> (usize, usize) {
        let image = Some(&*self.0);
        (CGImage::width(image), CGImage::height(image))
    }

    /// Display P3 pixels of that size, with the picture covering all of them.
    pub fn cover(&self, width: u32, height: u32) -> Result<Vec<u8>> {
        Ok(self.draw(width as usize, height as usize)?.0)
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

    pub fn from_pixels(mut pixels: Pixels) -> Result<Self> {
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

    pub fn pixels(&self) -> Result<Pixels> {
        let (width, height) = self.size();
        let (rgba, _) = self.draw(width, height)?;
        Ok(Pixels {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }

    pub fn jpeg(&self) -> Result<Vec<u8>> {
        let (width, height) = self.size();
        let (_, image) = self.draw(width, height)?;
        Self(image).encode(Format::Jpeg, 0.65, None)
    }

    /// Encodes as a file. Metadata may be that of the original, whose size and
    /// orientation are replaced.
    pub fn encode(
        &self,
        format: Format,
        quality: f64,
        metadata: Option<&Metadata>,
    ) -> Result<Vec<u8>> {
        let quality = CFNumber::new_f64(quality);
        let upright = CFNumber::new_i32(1);
        // SAFETY: the options have the types ImageIO documents, and are retained
        // by the dictionary.
        unsafe {
            let none = CFDictionary::<CFString, CFType>::empty();
            let metadata = metadata.map_or(none.as_opaque(), |metadata| &*metadata.0);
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

/// What a photo's metadata says, but not where it was taken.
fn without_place(all: &CFDictionary) -> Result<Metadata> {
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
        let left: &CFDictionary = &left;
        Ok(Metadata(left.retain()))
    }
}
