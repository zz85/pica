//! Reads and writes pictures where there's no ImageIO.

#[cfg(not(target_os = "macos"))]
pub use super::heif::{get_ready, writes as writes_heic};
use super::{
    Decode, Details, camera,
    develop::Negative,
    exif::{About, Exif},
    heif::{self, Colors},
    is_raw, raw,
};
use crate::export::{Format, Says};
use anyhow::{Context, Result, anyhow, bail, ensure};
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer, images::ImageRef,
};
use image::{DynamicImage, ImageDecoder as _, ImageEncoder as _, ImageReader, codecs::png};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use moxcms::{CicpProfile, ColorProfile, Layout, Matrix3d, TransformOptions, Xyzd};
use pica_edit::Pixels;
use rayon::prelude::*;
use std::{io::Cursor, path::Path, sync::LazyLock};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{
        bytestream::ZCursor,
        colorspace::ColorSpace,
        options::{DecoderOptions, JpegScale},
    },
};

/// The system's own parts set nothing aside here.
pub fn tidy<T>(what: impl FnOnce() -> T) -> T {
    what()
}

/// Nothing is done with fewer pixels at once by one thread.
const PART: usize = 1 << 18;
/// The longest side a JPEG can have.
const LONGEST_JPEG: usize = 65_535;

static WIDE: LazyLock<ColorProfile> = LazyLock::new(ColorProfile::new_display_p3);
static WIDE_BYTES: LazyLock<Vec<u8>> =
    LazyLock::new(|| for_others(&WIDE).expect("a profile that was made here"));

/// A profile for a file, in the form that other programs expect. moxcms calls Display P3
/// what cinemas have, and doesn't say how white was adapted.
pub fn for_others(profile: &ColorProfile) -> Result<Vec<u8>> {
    let mut profile = profile.clone();
    let daylight = [
        [1.047_811_2, 0.022_886_6, -0.050_127_0],
        [0.029_542_4, 0.990_484_4, -0.017_049_1],
        [-0.009_234_5, 0.015_043_6, 0.752_131_6],
    ];
    profile.cicp = None;
    profile.chromatic_adaptation = Some(Matrix3d { v: daylight });
    let paper = Xyzd::new(0.9642, 1.0, 0.8249);
    (profile.white_point, profile.media_white_point) = (paper, Some(paper));
    let mut bytes = profile.encode()?;
    // Readers of PNG don't take one of another length.
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let size = u32::try_from(bytes.len())?.to_be_bytes();
    bytes[..4].copy_from_slice(&size);
    Ok(bytes)
}

enum Kind {
    Jpeg,
    Heif,
    /// What a sensor saw.
    Negative(Box<Negative>),
    Other,
}

/// A file with a picture in it.
pub struct Original {
    bytes: Vec<u8>,
    kind: Kind,
    /// As it's stored, which may be on its side.
    size: (u32, u32),
    /// The same for the photo, if this is only a smaller picture of it.
    full: (u32, u32),
    exif: Option<Vec<u8>>,
    about: About,
}

fn is_heif(bytes: &[u8]) -> bool {
    const BRANDS: [&[u8]; 10] = [
        b"heic", b"heix", b"heim", b"heis", b"hevc", b"mif1", b"msf1", b"heif", b"avif", b"avis",
    ];
    let brand = bytes.get(4..12);
    brand.is_some_and(|brand| &brand[..4] == b"ftyp" && BRANDS.contains(&&brand[4..]))
}

fn jpeg(bytes: &[u8], scale: Option<JpegScale>) -> JpegDecoder<ZCursor<&[u8]>> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(LONGEST_JPEG)
        .set_max_height(LONGEST_JPEG)
        .jpeg_set_scale(scale);
    JpegDecoder::new_with_options(ZCursor::new(bytes), options)
}

fn damaged(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("the picture is damaged: {error}")
}

impl Original {
    pub fn open(path: &Path) -> Result<Self> {
        if !is_raw(path) {
            return Self::new(std::fs::read(path)?);
        }
        let raw = raw::open(path);
        if raw.as_ref().map_or(true, |raw| raw.is_small()) {
            match Negative::new(&std::fs::read(path)?) {
                Ok(Some(negative)) => return Ok(Self::developed(negative)),
                // A small picture is better than none.
                Err(error) if raw.is_err() => return Err(error),
                _ => {}
            }
        }
        let raw = raw?;
        let mut original = Self::new(raw.jpeg)?;
        original.full = raw.full;
        if let Some(exif) = raw.exif.as_deref().and_then(Exif::new) {
            let (own, about) = (&original.about, exif.about());
            let is_adobe = own.is_adobe || about.is_adobe;
            // Some say more in the picture than around it.
            if about.taken.is_some() || own.taken.is_none() {
                original.about = About { is_adobe, ..about };
                original.exif = raw.exif;
            }
        }
        Ok(original)
    }

    fn developed(negative: Negative) -> Self {
        Self {
            bytes: Vec::new(),
            size: negative.size(),
            full: negative.size(),
            exif: None,
            about: negative.exif().about(),
            kind: Kind::Negative(Box::new(negative)),
        }
    }

    pub fn from_bytes(image: &[u8]) -> Result<Self> {
        Self::new(image.to_vec())
    }

    fn new(bytes: Vec<u8>) -> Result<Self> {
        let (kind, size, exif) = if bytes.starts_with(&[0xff, 0xd8]) {
            let mut decoder = jpeg(&bytes, None);
            decoder.decode_headers().map_err(damaged)?;
            let (width, height) = decoder.dimensions().context("no size")?;
            let exif = decoder.exif().cloned();
            (Kind::Jpeg, (width as u32, height as u32), exif)
        } else if is_heif(&bytes) {
            let opened = heif::Opened::new(&bytes)?;
            (Kind::Heif, opened.size(), opened.exif())
        } else {
            let mut decoder = Self::decoder(&bytes)?;
            let exif = match bytes.get(..4) {
                // It's made the same way.
                Some(b"II\x2a\0" | b"MM\0\x2a") => Some(bytes.clone()),
                _ => decoder.exif_metadata().ok().flatten(),
            };
            (Kind::Other, decoder.dimensions(), exif)
        };
        ensure!(size.0 > 0 && size.1 > 0, "no picture inside");
        let known = exif.as_deref().and_then(Exif::new);
        let mut about = known.map_or_else(About::default, |exif| exif.about());
        // Those come out upright.
        if matches!(kind, Kind::Heif) {
            about.orientation = 1;
        }
        Ok(Self {
            bytes,
            kind,
            size,
            full: size,
            exif,
            about,
        })
    }

    fn decoder(bytes: &[u8]) -> Result<impl image::ImageDecoder + '_> {
        let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        ensure!(reader.format().is_some(), "not an image");
        reader.into_decoder().map_err(damaged)
    }

    /// What a Live Photo has in common with its clip.
    pub fn pairing(&self) -> Option<String> {
        self.about.pairing.clone()
    }

    fn is_on_its_side(&self) -> bool {
        self.about.orientation >= 5
    }

    pub fn details(&self) -> Result<Details> {
        let (mut width, mut height) = self.full;
        if self.is_on_its_side() {
            (width, height) = (height, width);
        }
        let about = self.about.clone();
        Ok(Details {
            width,
            height,
            taken: about.taken,
            zone: about.zone,
            camera: camera(about.make, about.model),
            lens: about.lens,
            // One without the other is no place at all.
            latitude: about.longitude.and(about.latitude),
            longitude: about.latitude.and(about.longitude),
            exposure: about.exposure,
            aperture: about.aperture,
            iso: about.iso,
            focal_length: about.focal_length,
            seconds: None,
        })
    }

    /// The whole picture, the way it's stored: maybe on its side.
    pub fn whole(&self) -> Result<Picture> {
        let (picture, profile) = self.decode(u32::MAX)?;
        Ok(picture.in_wide_colors(profile))
    }

    /// An upright picture that isn't larger than this on either side.
    pub fn smaller(&self, longest: u32, decode: Decode) -> Option<Picture> {
        let found = match decode {
            Decode::Embedded => self.preview(),
            Decode::Either | Decode::Photo => self.decode(longest).ok(),
        };
        let (picture, profile) = found?;
        let size = picture.width.max(picture.height);
        let picture = if size > longest {
            let scale = f64::from(longest) / f64::from(size);
            let side = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
            let to = (side(picture.width), side(picture.height));
            picture.scaled(to).ok()?
        } else {
            picture
        };
        // There's less to do for that with a small one.
        let picture = picture.in_wide_colors(profile);
        Some(picture.turned(self.about.orientation))
    }

    /// The small picture that's stored with it, if it's of all of it.
    fn preview(&self) -> Option<(Picture, Option<ColorProfile>)> {
        let Kind::Heif = self.kind else { return None };
        let opened = heif::Opened::new(&self.bytes).ok()?;
        let small = Picture::from(opened.preview()?);
        let shape = |width: u32, height: u32| f64::from(width) / f64::from(height);
        let (own, all) = (
            shape(small.width, small.height),
            shape(self.size.0, self.size.1),
        );
        ((own / all - 1.0).abs() < 0.03).then(|| (small, profile_of(opened.colors())))
    }

    /// Decodes it, and says what its colors mean. It may be smaller than it is, but not
    /// smaller than it's needed.
    fn decode(&self, longest: u32) -> Result<(Picture, Option<ColorProfile>)> {
        match &self.kind {
            Kind::Jpeg => {
                let own = self.size.0.max(self.size.1);
                let scale = [
                    (8, JpegScale::Eighth),
                    (4, JpegScale::Quarter),
                    (2, JpegScale::Half),
                ];
                // From twice as many pixels, a small picture comes out as from all of them.
                let enough = |part: u32| u64::from(own / part) >= u64::from(longest) * 3 / 2;
                let scale = scale.into_iter().find(|(part, _)| enough(*part));
                let mut decoder = jpeg(&self.bytes, scale.map(|scale| scale.1));
                let rgba = decoder.decode().map_err(damaged)?;
                let part = scale.map_or(1, |scale| scale.0);
                let (width, height) = (self.size.0.div_ceil(part), self.size.1.div_ceil(part));
                let picture = Picture::new(width, height, rgba)?;
                let profile = decoder.icc_profile();
                let profile = profile.and_then(|p| ColorProfile::new_from_slice(&p).ok());
                let adobe = || self.about.is_adobe.then(ColorProfile::new_adobe_rgb);
                Ok((picture, profile.or_else(adobe)))
            }
            Kind::Heif => {
                let opened = heif::Opened::new(&self.bytes)?;
                Ok((opened.picture()?.into(), profile_of(opened.colors())))
            }
            Kind::Negative(negative) => {
                let (width, height, rgba) = negative.develop(longest)?;
                Ok((Picture::new(width, height, rgba)?, Some(WIDE.clone())))
            }
            Kind::Other => {
                let mut decoder = Self::decoder(&self.bytes)?;
                let profile = decoder.icc_profile().ok().flatten();
                let profile = profile.and_then(|p| ColorProfile::new_from_slice(&p).ok());
                let picture = DynamicImage::from_decoder(decoder).map_err(damaged)?;
                let has_holes = picture.color().has_alpha();
                let picture = picture.into_rgba8();
                let (width, height) = picture.dimensions();
                let mut rgba = picture.into_raw();
                if has_holes {
                    // What can be seen through is black.
                    for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
                        for color in [r, g, b] {
                            *color = (u16::from(*color) * u16::from(*a) / 255) as u8;
                        }
                        *a = 255;
                    }
                }
                Ok((Picture::new(width, height, rgba)?, profile))
            }
        }
    }

    /// What a copy of it should say.
    pub fn says(&self, says: Says) -> Result<Option<Metadata>> {
        Ok((says != Says::Nothing).then(|| Metadata {
            exif: match &self.kind {
                Kind::Negative(negative) => Some(negative.exif().bytes().to_vec()),
                _ => self.exif.clone(),
            },
            words: match (says, &self.kind) {
                (Says::Everything, Kind::Jpeg) => words(&self.bytes),
                (Says::NoPlace, Kind::Jpeg) => words(&self.bytes).and_then(|w| without_place(&w)),
                _ => None,
            },
            with_place: says == Says::Everything,
        }))
    }
}

/// What's said about a photo in a file.
pub struct Metadata {
    exif: Option<Vec<u8>>,
    /// What people wrote about it, in the way that news agencies do.
    words: Option<Vec<u8>>,
    with_place: bool,
}

/// The part of a JPEG with what people wrote about it.
fn words(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut at = 2;
    loop {
        let &[0xff, marker, high, low] = jpeg.get(at..)?.first_chunk()? else {
            return None;
        };
        let size = usize::from(u16::from_be_bytes([high, low]));
        let inside = jpeg.get(at + 4..at + 2 + size)?;
        match marker {
            0xed if inside.starts_with(b"Photoshop 3.0\0") => return Some(inside.to_vec()),
            // The picture starts here.
            0xda => return None,
            _ => at += 2 + size,
        }
    }
}

/// The same words, except for those that say where it was. None if nothing is left.
fn without_place(words: &[u8]) -> Option<Vec<u8>> {
    // The place in the town, the town, the state, and the country twice. Then places that
    // the content is about, as a code and as a name.
    const PLACES: [u8; 7] = [92, 90, 95, 100, 101, 26, 27];
    const START: &[u8] = b"Photoshop 3.0\0";
    let mut rest = words.strip_prefix(START)?;
    let mut kept = Vec::new();
    while let Some(block) = rest.strip_prefix(b"8BIM") {
        // A number, a name with its length, and how much there is. All of them are even.
        let number = block.first_chunk::<2>()?;
        let name = (1 + usize::from(*block.get(2)?)).next_multiple_of(2);
        let inside = block.get(2 + name..)?;
        let size = u32::from_be_bytes(*inside.first_chunk()?) as usize;
        let mut lines = inside.get(4..size.checked_add(4)?)?;
        rest = inside.get(4 + size.next_multiple_of(2)..).unwrap_or(&[]);
        // Others are for programs, and could say anything.
        if number != &[4, 4] {
            continue;
        }
        while let Some(&[0x1c, record, line, high, low]) = lines.first_chunk() {
            let size = usize::from(u16::from_be_bytes([high, low]));
            let (whole, after) = lines.split_at_checked(5 + size)?;
            if record != 2 || !PLACES.contains(&line) {
                kept.extend(whole);
            }
            lines = after;
        }
    }
    if kept.is_empty() {
        return None;
    }
    let size = (kept.len() as u32).to_be_bytes();
    if !kept.len().is_multiple_of(2) {
        kept.push(0);
    }
    Some([START, b"8BIM\x04\x04\0\0", &size, &kept].concat())
}

fn profile_of(colors: Colors) -> Option<ColorProfile> {
    match colors {
        Colors::Profile(bytes) => ColorProfile::new_from_slice(&bytes).ok(),
        Colors::Codes(primaries, transfer, matrix) => {
            let profile = CicpProfile {
                color_primaries: primaries.try_into().ok()?,
                transfer_characteristics: transfer.try_into().ok()?,
                matrix_coefficients: matrix.try_into().ok()?,
                full_range: true,
            };
            Some(ColorProfile::new_from_cicp(profile))
        }
        Colors::Unknown => None,
    }
}

/// Red, green, blue and 255 for each pixel.
pub struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl From<heif::Decoded> for Picture {
    fn from(decoded: heif::Decoded) -> Self {
        Self {
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba,
        }
    }
}

impl Picture {
    fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self> {
        let size = width as usize * height as usize * 4;
        ensure!(size > 0 && rgba.len() == size, "bad picture size");
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    pub fn from_pixels(pixels: Pixels) -> Result<Self> {
        Self::new(pixels.width, pixels.height, pixels.rgba)
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width as usize, self.height as usize)
    }

    pub fn pixels(self) -> Result<Pixels> {
        Ok(Pixels {
            width: self.width,
            height: self.height,
            rgba: self.rgba,
        })
    }

    /// As large as needed to cover an area of that size, and nothing beyond it.
    pub fn cover(&self, width: u32, height: u32) -> Result<Vec<u8>> {
        let options = ResizeOptions::new().fit_into_destination(None);
        self.resized((width, height), options)
    }

    fn scaled(&self, (width, height): (u32, u32)) -> Result<Self> {
        let rgba = self.resized((width, height), ResizeOptions::new())?;
        Self::new(width, height, rgba)
    }

    fn resized(&self, (width, height): (u32, u32), options: ResizeOptions) -> Result<Vec<u8>> {
        let from = ImageRef::new(self.width, self.height, &self.rgba, PixelType::U8x4)?;
        let mut to = fast_image_resize::images::Image::new(width, height, PixelType::U8x4);
        let options = options
            .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
            .use_alpha(false);
        Resizer::new().resize(&from, &mut to, &options)?;
        Ok(to.into_vec())
    }

    /// Turns colors into those of Display P3. Without a profile, they're sRGB.
    fn in_wide_colors(mut self, profile: Option<ColorProfile>) -> Self {
        // Some colors, to see whether anything would change at all.
        let samples: Vec<u8> = (0..125u32)
            .flat_map(|n| [n % 5, n / 5 % 5, n / 25, 4].map(|part| (part * 255 / 4) as u8))
            .collect();
        let to_wide = |from: &ColorProfile| {
            let options = TransformOptions::default();
            let made = from.create_transform_8bit(Layout::Rgba, &WIDE, Layout::Rgba, options);
            made.ok()
        };
        // One that's for printers, or broken, can't be used for these.
        let transform = profile.as_ref().and_then(to_wide);
        let Some(transform) = transform.or_else(|| to_wide(&ColorProfile::new_srgb())) else {
            return self;
        };
        let mut seen = vec![0; samples.len()];
        let done = transform.transform(&samples, &mut seen);
        let same = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 1;
        if done.is_err() || samples.iter().zip(&seen).all(same) {
            return self;
        }
        self.rgba.par_chunks_mut(PART * 4).for_each(|part| {
            let from = part.to_vec();
            let _ = transform.transform(&from, part);
        });
        self
    }

    /// Turns it upright, given how the camera was held.
    fn turned(self, orientation: u32) -> Self {
        let (width, height) = self.size();
        let (to_width, to_height) = match orientation {
            5.. => (height, width),
            _ => (width, height),
        };
        // Where a pixel comes from.
        let from = |x: usize, y: usize| match orientation {
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (y, height - 1 - x),
            7 => (width - 1 - y, height - 1 - x),
            _ => (width - 1 - y, x),
        };
        if !(2..=8).contains(&orientation) {
            return self;
        }
        let pixels = self.rgba.as_chunks::<4>().0;
        let mut rgba = vec![0; self.rgba.len()];
        let rows = rgba.par_chunks_mut(to_width * 4).enumerate();
        rows.for_each(|(y, row)| {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (x, y) = from(x, y);
                *pixel = pixels[y * width + x];
            }
        });
        Self {
            width: to_width as u32,
            height: to_height as u32,
            rgba,
        }
    }

    /// For looking at it here, and as small as that allows.
    pub fn jpeg(&self) -> Result<Vec<u8>> {
        self.as_jpeg(65, false, None)
    }

    /// Encodes as a file.
    pub fn encode(
        &self,
        format: Format,
        quality: f64,
        metadata: Option<&Metadata>,
    ) -> Result<Vec<u8>> {
        match format {
            Format::Jpeg => self.as_jpeg((quality * 100.0).round() as u8, true, metadata),
            Format::Png => {
                let mut out = Vec::new();
                let (fast, filter) = (png::CompressionType::Default, png::FilterType::Adaptive);
                let mut encoder = png::PngEncoder::new_with_quality(&mut out, fast, filter);
                encoder.set_icc_profile(WIDE_BYTES.clone())?;
                if let Some(exif) = metadata.and_then(|m| self.exif(m)) {
                    encoder.set_exif_metadata(exif)?;
                }
                let pixels = self.rgba.as_chunks::<4>().0.iter();
                let rgb: Vec<u8> = pixels.flat_map(|[r, g, b, _]| [*r, *g, *b]).collect();
                let kind = image::ExtendedColorType::Rgb8;
                encoder.write_image(&rgb, self.width, self.height, kind)?;
                Ok(out)
            }
            Format::Heic => {
                let (size, exif) = (
                    (self.width, self.height),
                    metadata.and_then(|m| self.exif(m)),
                );
                heif::write(size, &self.rgba, quality, &WIDE_BYTES, exif.as_deref())
            }
            Format::Original => bail!("there's nothing to write"),
        }
    }

    fn exif(&self, metadata: &Metadata) -> Option<Vec<u8>> {
        let exif = Exif::new(metadata.exif.as_deref()?)?;
        let size = (self.width, self.height);
        exif.for_copy(size, metadata.with_place).ok()
    }

    fn as_jpeg(&self, quality: u8, tight: bool, metadata: Option<&Metadata>) -> Result<Vec<u8>> {
        let (Ok(width), Ok(height)) = (u16::try_from(self.width), u16::try_from(self.height))
        else {
            bail!("a JPEG can't be that large");
        };
        let mut out = Vec::new();
        let mut encoder = Encoder::new(&mut out, quality.clamp(1, 100));
        encoder.set_optimized_huffman_tables(tight);
        encoder.set_sampling_factor(match quality {
            90.. => SamplingFactor::R_4_4_4,
            _ => SamplingFactor::R_4_2_0,
        });
        if let Some(exif) = metadata.and_then(|m| self.exif(m)) {
            encoder.add_exif_metadata(&exif)?;
        }
        if let Some(words) = metadata.and_then(|m| m.words.clone()) {
            encoder.add_app_segment(13, words)?;
        }
        encoder.add_icc_profile(&WIDE_BYTES)?;
        encoder.encode(&self.rgba, width, height, ColorType::Rgba)?;
        Ok(out)
    }
}
