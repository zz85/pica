//! What a photo is worth at a glance: whether it's sharp, how good it looks, and
//! what it looks like in general.
//!
//! Apple's Vision says most of that. It runs on this Mac, and only numbers are
//! kept: nothing about who is in a photo.

use crate::{
    similar::Sketch,
    subject::{perform, request_error},
    view::Looks,
    why::Why,
};
use anyhow::{Context as _, Result, ensure};
use objc2::rc::autoreleasepool;
use objc2_foundation::NSArray;
use objc2_vision::{
    VNCalculateImageAestheticsScoresRequest, VNDetectFaceCaptureQualityRequest, VNElementType,
    VNGenerateImageFeaturePrintRequest,
};
use pica_edit::Pixels;
use std::sync::LazyLock;

/// What was found out about a photo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glance {
    /// How good it looks, from -1 to 1.
    pub beauty: f32,
    /// Something to look up later rather than to remember: a receipt, a screen.
    pub is_note: bool,
    /// How well people came out, from 0 to 1. The larger a face, the more it
    /// counts. None if there are no faces.
    pub faces: Option<f32>,
    /// How much fine detail there is where it's sharpest.
    pub sharp: f32,
    /// How bright the darkest and the brightest parts are, from 0 to 1.
    pub light: (f32, f32),
    pub print: Print,
    /// [`Sketch::hash`], for finding the same picture in another size.
    pub hash: u64,
}

/// Below this, not even the sharpest part of a photo is sharp. See `library-bench
/// glance`.
const BLURRY: f32 = 0.4;
/// Up to here, a photo that also looks bad isn't sharp either.
const SOFT: f32 = 0.5;
const UGLY: f32 = 0.4;
/// If nothing is brighter than this, hardly anything can be seen.
const DARK: f32 = 0.15;
/// The same if light and dark are no further apart.
const FLAT: f32 = 0.12;
/// Papers and screens look worse than this. Better photos of such things may be
/// more than notes.
const PLAIN: f32 = 0.2;
/// If a part of two scores differs by less, nobody could tell.
const LITTLE: f32 = 0.02;

impl Glance {
    pub fn is_blurry(&self) -> bool {
        self.sharp < BLURRY || self.sharp < SOFT && self.beauty < UGLY
    }

    /// Whether it's black, white or fog.
    pub fn is_empty(&self) -> bool {
        self.light.1 < DARK || self.is_flat()
    }

    /// Whether there's too little to see to tell it from others.
    pub fn is_flat(&self) -> bool {
        self.light.1 - self.light.0 < FLAT
    }

    /// Whether a camera took it of something to look up later.
    pub fn is_plain_note(&self) -> bool {
        self.is_note && self.beauty < PLAIN
    }

    /// How good it is next to others of the same. How it looks counts most, then
    /// how people came out, and it should be sharp.
    pub fn score(&self) -> f32 {
        self.parts().iter().map(|part| part.1).sum()
    }

    /// What the score is made of.
    fn parts(&self) -> [(Why, f32); 6] {
        let fault = |is_there: bool| if is_there { -0.3 } else { 0.0 };
        [
            (Why::Looks, 0.5 * self.beauty),
            (Why::Faces, 0.35 * self.faces.unwrap_or(0.0)),
            (Why::Sharp, 0.25 * self.sharp.min(1.0)),
            (Why::Blurry, fault(self.is_blurry())),
            (self.emptiness(), fault(self.is_empty())),
            (Why::Paper, fault(self.is_plain_note())),
        ]
    }

    /// Why its score is lower than that of a better one, and what made the largest
    /// difference first.
    pub(crate) fn behind(&self, better: &Self) -> Vec<Why> {
        let pairs = self.parts().into_iter().zip(better.parts());
        let mut why: Vec<(Why, f32)> = pairs
            .map(|((why, own), (_, other))| (why, other - own))
            .filter(|part| part.1 >= LITTLE)
            .collect();
        why.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut why: Vec<Why> = why.into_iter().map(|part| part.0).collect();
        if why.contains(&Why::Blurry) {
            // That says it already.
            why.retain(|why| *why != Why::Sharp);
        }
        if why.is_empty() {
            why.push(Why::Alike);
        }
        why
    }

    /// Why there's not much to see, given that it's so.
    fn emptiness(&self) -> Why {
        match self.light.1 < DARK {
            true => Why::Dark,
            false => Why::Flat,
        }
    }

    /// What speaks against it by itself.
    pub(crate) fn faults(&self) -> Vec<Why> {
        let empty = self.is_empty().then(|| self.emptiness());
        let blurry = self.is_blurry().then_some(Why::Blurry);
        empty.into_iter().chain(blurry).collect()
    }

    /// The same in a word.
    pub fn looks(&self) -> Looks {
        match self.score() {
            _ if self.is_note => Looks::Note,
            ..0.05 => Looks::Bad,
            0.05..0.4 => Looks::Unknown,
            0.4..0.6 => Looks::Good,
            _ => Looks::Best,
        }
    }
}

/// What a photo looks like. Those of the same things have most bits in common.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Print(pub [u64; 4]);

impl Print {
    /// How many bits are different, of 256. Photos that have nothing to do with
    /// each other differ in about a third of them.
    pub fn apart(self, other: Self) -> u32 {
        let pairs = self.0.iter().zip(other.0);
        pairs.map(|(a, b)| (a ^ b).count_ones()).sum()
    }

    /// Asks in 256 random directions which way a list of numbers points.
    fn new(features: &[f32]) -> Self {
        let mut bits = [0; 4];
        for (at, signs) in DIRECTIONS.iter().enumerate() {
            let one = |(value, sign): (&f32, &f32)| value * sign;
            let sum: f32 = features.iter().zip(signs).map(one).sum();
            bits[at / 64] |= u64::from(sum > 0.0) << (at % 64);
        }
        Self(bits)
    }
}

/// How many numbers Vision describes a photo with.
const FEATURES: usize = 768;
/// Always the same, because prints are kept.
static DIRECTIONS: LazyLock<Vec<[f32; FEATURES]>> = LazyLock::new(|| {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut sign = || {
        // Xorshift.
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if state >> 63 == 0 { 1.0 } else { -1.0 }
    };
    let mut one = || std::array::from_fn(|_| sign());
    (0..256).map(|_| one()).collect()
});

/// Looks at a thumbnail, given as it's stored and as pixels.
pub fn look(jpeg: &[u8], pixels: &Pixels) -> Result<Glance> {
    let seen = autoreleasepool(|_| see(jpeg))?;
    let grey = Grey::new(pixels);
    Ok(Glance {
        hash: Sketch::new(pixels).hash(),
        sharp: grey.sharpness(),
        light: grey.light(),
        ..seen
    })
}

fn see(jpeg: &[u8]) -> Result<Glance> {
    // SAFETY: these are made and used on this thread only, and Vision has set
    // their results by the time it returns.
    unsafe {
        let beauty = VNCalculateImageAestheticsScoresRequest::new();
        let faces = VNDetectFaceCaptureQualityRequest::new();
        let print = VNGenerateImageFeaturePrintRequest::new();
        let all = NSArray::from_slice(&[&***beauty, &***faces, &***print]);
        perform(jpeg, &all).map_err(request_error)?;

        let beauty = beauty.results().and_then(|found| found.firstObject());
        let beauty = beauty.context("Vision has no opinion")?;
        let print = print.results().and_then(|found| found.firstObject());
        let print = print.context("Vision sees nothing")?;
        ensure!(
            print.elementType() == VNElementType::Float && print.elementCount() == FEATURES,
            "Vision describes photos in another way now"
        );
        let bytes = print.data().to_vec();
        let numbers = bytes.as_chunks::<4>().0.iter();
        let features: Vec<f32> = numbers.map(|n| f32::from_ne_bytes(*n)).collect();
        let (mut sum, mut weight) = (0.0, 0.0);
        for face in faces.results().into_iter().flatten() {
            let height = face.boundingBox().size.height as f32;
            let quality = face.faceCaptureQuality().map_or(0.0, |q| q.as_f32());
            sum += quality * height;
            weight += height;
        }
        Ok(Glance {
            beauty: beauty.overallScore(),
            is_note: beauty.isUtility(),
            faces: (weight > 0.0).then(|| sum / weight),
            print: Print::new(&features),
            ..Glance::default()
        })
    }
}

/// The brightness of each pixel.
struct Grey {
    width: usize,
    values: Vec<f32>,
}

impl Grey {
    fn new(pixels: &Pixels) -> Self {
        let rgba = pixels.rgba.as_chunks::<4>().0.iter();
        let grey = |[r, g, b, _]: &[u8; 4]| {
            0.25 * f32::from(*r) + 0.65 * f32::from(*g) + 0.1 * f32::from(*b)
        };
        Self {
            width: pixels.width as usize,
            values: rgba.map(grey).collect(),
        }
    }

    /// Most photos are out of focus somewhere, so only the sharpest parts count.
    /// What matters is how steep edges are, not how many there are.
    fn sharpness(&self) -> f32 {
        const PART: usize = 32;
        /// Noise in an even surface isn't detail.
        const FLOOR: f32 = 60.0;
        let (width, height) = (self.width, self.values.len() / self.width.max(1));
        let mut parts = Vec::new();
        for top in (1..height.saturating_sub(PART)).step_by(PART) {
            for left in (1..width.saturating_sub(PART)).step_by(PART) {
                let (mut sum, mut squares, mut edges) = (0.0, 0.0, 0.0);
                for y in top..top + PART {
                    for at in y * width + left..y * width + left + PART {
                        let v = &self.values;
                        let around = v[at - 1] + v[at + 1] + v[at - width] + v[at + width];
                        let edge = 4.0 * v[at] - around;
                        sum += v[at];
                        squares += v[at] * v[at];
                        edges += edge * edge;
                    }
                }
                let count = (PART * PART) as f32;
                let spread = squares / count - (sum / count) * (sum / count);
                parts.push((edges / count / (spread + FLOOR)).sqrt());
            }
        }
        parts.sort_by(|a, b| b.total_cmp(a));
        parts.get(1).copied().unwrap_or(0.0)
    }

    fn light(&self) -> (f32, f32) {
        let mut counts = [0usize; 256];
        for value in &self.values {
            counts[*value as usize & 255] += 1;
        }
        let at = |part: usize| {
            let mut left = self.values.len() * part / 100;
            let found = counts.iter().position(|count| {
                let here = *count > left;
                left = left.saturating_sub(*count);
                here
            });
            found.unwrap_or(0) as f32 / 255.0
        };
        (at(2), at(98))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A street of houses, seen through a lens that's this many pixels off.
    fn street(blur: usize) -> Pixels {
        let (width, height) = (512, 384);
        let sharp = |x: usize, y: usize| {
            let house = (x / 48 * 7 + y / 64 * 5) % 6;
            let window = x % 48 > 12 && x % 48 < 30 && y % 64 > 20 && y % 64 < 44;
            if window {
                235.0
            } else {
                40.0 + house as f32 * 25.0
            }
        };
        Pixels::from_fn(width, height, |x, y| {
            let (mut sum, mut count) = (0.0, 0.0);
            for down in 0..=blur {
                for across in 0..=blur {
                    sum += sharp(x as usize + across, y as usize + down);
                    count += 1.0;
                }
            }
            [(sum / count) as u8; 3]
        })
    }

    #[test]
    fn a_blurry_photo_has_no_sharp_part() {
        let sharpness = |pixels: &Pixels| Grey::new(pixels).sharpness();
        let [clear, soft, blurry] = [0, 3, 9].map(|blur| sharpness(&street(blur)));
        assert!(clear > soft && soft > blurry, "{clear} {soft} {blurry}");
        assert!(clear > SOFT && blurry < BLURRY, "{clear} {blurry}");
        // A plane in the sky is enough.
        let mut sky = Pixels::from_fn(512, 384, |_, y| [90, 120 + (y / 8) as u8, 220]);
        let plane = street(0);
        for y in 100..220 {
            let at = |x: usize| (y * 512 + x) * 4;
            let part = at(200)..at(330);
            sky.rgba[part.clone()].copy_from_slice(&plane.rgba[part]);
        }
        assert!(sharpness(&sky) > SOFT, "{}", sharpness(&sky));
    }

    #[test]
    fn a_lower_score_has_its_reasons() {
        let good = Glance {
            beauty: 0.6,
            faces: Some(0.8),
            sharp: 0.9,
            light: (0.0, 1.0),
            ..Glance::default()
        };
        let behind = |change: fn(&mut Glance)| {
            let mut own = good;
            change(&mut own);
            assert!(own.score() <= good.score());
            own.behind(&good)
        };
        assert_eq!(behind(|_| ()), [Why::Alike]);
        assert_eq!(behind(|own| own.beauty = 0.59), [Why::Alike]);
        assert_eq!(behind(|own| own.sharp = 0.7), [Why::Sharp]);
        // The largest difference comes first, and what's better isn't mentioned.
        let why = behind(|own| (own.beauty, own.faces, own.sharp) = (0.5, Some(0.2), 1.0));
        assert_eq!(why, [Why::Faces, Why::Looks]);
        // Blurry says more than less sharp, and dark isn't the same as empty.
        assert_eq!(behind(|own| own.sharp = 0.2), [Why::Blurry]);
        assert_eq!(behind(|own| own.light = (0.0, 0.1)), [Why::Dark]);
        assert_eq!(behind(|own| own.light = (0.8, 0.9)), [Why::Flat]);
        let black = Glance {
            light: (0.0, 0.05),
            ..Glance::default()
        };
        assert_eq!(black.faults(), [Why::Dark, Why::Blurry]);
        assert!(good.faults().is_empty());
    }

    #[test]
    fn light_is_measured_without_the_extremes() {
        let light = |f: fn(u32) -> u8| {
            let pixels = Pixels::from_fn(100, 100, |x, y| [f(y * 100 + x); 3]);
            let light = Grey::new(&pixels).light();
            Glance {
                light,
                sharp: 1.0,
                ..Glance::default()
            }
        };
        // One lamp in the night is no photo.
        assert!(light(|at| if at < 100 { 255 } else { 10 }).is_empty());
        assert!(light(|at| if at < 500 { 255 } else { 10 }).light.1 > 0.9);
        assert!(light(|_| 250).is_flat() && !light(|at| (at % 200) as u8).is_empty());
    }

    #[test]
    fn vision_says_what_a_photo_is_worth() {
        let glance = |pixels: &Pixels| {
            let jpeg = crate::media::from_pixels(pixels.clone()).unwrap().1;
            look(&jpeg, pixels).unwrap()
        };
        let (first, same) = (glance(&street(0)), glance(&street(0)));
        assert_eq!(first, same);
        assert!((-1.0..=1.0).contains(&first.beauty) && first.faces.is_none());
        let blurry = glance(&street(9));
        assert!(blurry.is_blurry() && !first.is_blurry());
        assert!(first.score() > blurry.score());
        assert_eq!(first.print.apart(first.print), 0);
        let sea = Pixels::from_fn(512, 384, |x, y| {
            let wave = ((x as f32 / 17.0).sin() * 20.0 + (y as f32 / 5.0).cos() * 20.0) as i32;
            [40, (110 + wave) as u8, (180 + wave) as u8]
        });
        assert!(first.print.apart(glance(&sea).print) > 20);
    }
}
