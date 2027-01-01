//! Asks Apple's Vision about pictures. It runs on this Mac.

use crate::{
    glance::{Glance, Print},
    subject::Subject,
};
use anyhow::{Context as _, Result, anyhow, ensure};
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError};
use objc2_vision::{
    VNCalculateImageAestheticsScoresRequest, VNDetectFaceCaptureQualityRequest,
    VNDetectFaceRectanglesRequest, VNElementType, VNGenerateAttentionBasedSaliencyImageRequest,
    VNGenerateImageFeaturePrintRequest, VNImageRequestHandler, VNRequest,
};
use std::sync::{Condvar, LazyLock, Mutex};

/// How many threads may ask Vision at once. With as many as there are cores, all of
/// them end up waiting for each other forever.
const THREADS: usize = 3;
static FREE: Mutex<usize> = Mutex::new(THREADS);
static FREED: Condvar = Condvar::new();

/// Asks Vision about an encoded picture. The requests have the answers then.
///
/// # Safety
///
/// They must have been made on this thread, for this picture only.
unsafe fn perform(picture: &[u8], requests: &NSArray<VNRequest>) -> Result<(), Retained<NSError>> {
    // There are no options that could have a wrong type.
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &NSData::with_bytes(picture),
        &NSDictionary::new(),
    );
    let free = FREE.lock().unwrap();
    *FREED.wait_while(free, |free| *free == 0).unwrap() -= 1;
    let done = handler.performRequests_error(requests);
    *FREE.lock().unwrap() += 1;
    FREED.notify_one();
    done
}

fn request_error(error: Retained<NSError>) -> anyhow::Error {
    anyhow!("Vision says: {}", error.localizedDescription())
}

/// What it says about a photo in general.
pub fn glance(jpeg: &[u8]) -> Result<Glance> {
    autoreleasepool(|_| {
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
                print: print_of(&features),
                ..Glance::default()
            })
        }
    })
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

/// Asks in 256 random directions which way a list of numbers points.
fn print_of(features: &[f32]) -> Print {
    let mut bits = [0; 4];
    for (at, signs) in DIRECTIONS.iter().enumerate() {
        let one = |(value, sign): (&f32, &f32)| value * sign;
        let sum: f32 = features.iter().zip(signs).map(one).sum();
        bits[at / 64] |= u64::from(sum > 0.0) << (at % 64);
    }
    Print(bits)
}

/// What a photo is of.
pub fn subject(picture: &[u8]) -> Result<Option<Subject>> {
    autoreleasepool(|_| {
        // SAFETY: both are made and used on this thread only, and Vision has set
        // their results by the time it returns.
        unsafe {
            let faces = VNDetectFaceRectanglesRequest::new();
            let sights = VNGenerateAttentionBasedSaliencyImageRequest::new();
            let both = NSArray::from_slice(&[&***faces, &***sights]);
            perform(picture, &both).map_err(request_error)?;

            let faces = faces.results().into_iter().flatten();
            let faces: Vec<_> = faces.map(|face| part(face.boundingBox(), true)).collect();
            // People further away just happen to be there.
            let tallest = faces.iter().map(|face| face.height).fold(0.0, f64::max);
            let close = faces.into_iter().filter(|f| f.height > tallest * 0.4);
            if let Some(people) = close.reduce(Subject::with) {
                return Ok(Some(people));
            }
            let sights = sights.results().into_iter().flatten();
            let sights = sights.filter_map(|sight| sight.salientObjects()).flatten();
            let sights = sights.map(|sight| part(sight.boundingBox(), false));
            Ok(sights.reduce(Subject::with))
        }
    })
}

/// Vision counts from the bottom, and may reach outside.
fn part(found: CGRect, people: bool) -> Subject {
    let clamp = |v: f64| v.clamp(0.0, 1.0);
    let (left, right) = (found.origin.x, found.origin.x + found.size.width);
    let (low, high) = (found.origin.y, found.origin.y + found.size.height);
    let (x, y) = (clamp(left), clamp(1.0 - high));
    Subject {
        x,
        y,
        width: clamp(right) - x,
        height: clamp(1.0 - low) - y,
        people,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_counted_from_the_top_and_stay_inside() {
        let found = |x: f64, y, width, height| {
            let mut found = CGRect::ZERO;
            (found.origin.x, found.origin.y) = (x, y);
            (found.size.width, found.size.height) = (width, height);
            part(found, false)
        };
        let low = found(-0.1, 0.0, 0.5, 0.25);
        assert_eq!((low.x, low.y, low.height), (0.0, 0.75, 0.25));
        assert!((low.width - 0.4).abs() < 1e-9);
        let both = low.with(found(0.5, 0.5, 0.25, 0.5));
        assert_eq!(
            (both.x, both.y, both.width, both.height),
            (0.0, 0.0, 0.75, 1.0)
        );
        assert_eq!(both.middle(), (0.375, 0.5));
    }
}
