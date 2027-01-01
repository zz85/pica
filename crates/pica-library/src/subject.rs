//! Finds what a photo is of, so that a slideshow keeps it in view.
//!
//! Apple's Vision looks for faces, and otherwise for what people would look at
//! first. It runs on this Mac and nothing it finds is kept.

use anyhow::{Result, anyhow};
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError};
use objc2_vision::{
    VNDetectFaceRectanglesRequest, VNGenerateAttentionBasedSaliencyImageRequest,
    VNImageRequestHandler, VNRequest,
};
use std::sync::{Condvar, Mutex};

/// A part of a photo: left, top, width and height, each from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Subject {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// It's faces, so none of it should be cut off.
    pub people: bool,
}

impl Subject {
    /// Vision counts from the bottom, and may reach outside.
    fn new(found: CGRect, people: bool) -> Self {
        let clamp = |v: f64| v.clamp(0.0, 1.0);
        let (left, right) = (found.origin.x, found.origin.x + found.size.width);
        let (low, high) = (found.origin.y, found.origin.y + found.size.height);
        let (x, y) = (clamp(left), clamp(1.0 - high));
        Self {
            x,
            y,
            width: clamp(right) - x,
            height: clamp(1.0 - low) - y,
            people,
        }
    }

    fn with(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
            people: self.people,
        }
    }

    pub fn middle(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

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
pub(crate) unsafe fn perform(
    picture: &[u8],
    requests: &NSArray<VNRequest>,
) -> Result<(), Retained<NSError>> {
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

pub(crate) fn request_error(error: Retained<NSError>) -> anyhow::Error {
    anyhow!("Vision says: {}", error.localizedDescription())
}

/// Looks at an encoded picture, which should be small. Takes some 10 ms, but much
/// longer the first time. Knows nothing about people but where they are.
pub fn find(picture: &[u8]) -> Result<Option<Subject>> {
    autoreleasepool(|_| {
        // SAFETY: both are made and used on this thread only, and Vision has set
        // their results by the time it returns.
        unsafe {
            let faces = VNDetectFaceRectanglesRequest::new();
            let sights = VNGenerateAttentionBasedSaliencyImageRequest::new();
            let both = NSArray::from_slice(&[&***faces, &***sights]);
            perform(picture, &both).map_err(request_error)?;

            let faces = faces.results().into_iter().flatten();
            let faces: Vec<_> = faces
                .map(|face| Subject::new(face.boundingBox(), true))
                .collect();
            // People further away just happen to be there.
            let tallest = faces.iter().map(|face| face.height).fold(0.0, f64::max);
            let close = faces.into_iter().filter(|f| f.height > tallest * 0.4);
            if let Some(people) = close.reduce(Subject::with) {
                return Ok(Some(people));
            }
            let sights = sights.results().into_iter().flatten();
            let sights = sights.filter_map(|sight| sight.salientObjects()).flatten();
            let sights = sights.map(|sight| Subject::new(sight.boundingBox(), false));
            Ok(sights.reduce(Subject::with))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media;
    use pica_edit::Pixels;

    /// A dark picture with a bright ball in it.
    fn ball(x: f64, y: f64) -> Vec<u8> {
        let pixels = Pixels::from_fn(768, 512, |px, py| {
            let away = (px as f64 - x * 768.0).hypot(py as f64 - y * 512.0);
            if away < 60.0 {
                [230, 90, 40]
            } else {
                [30, 34, 40]
            }
        });
        media::from_pixels(pixels).unwrap().1
    }

    #[test]
    fn what_stands_out_is_the_subject() {
        for (x, y) in [(0.2, 0.3), (0.8, 0.7)] {
            let found = find(&ball(x, y)).unwrap().expect("there's a ball");
            // What it calls that can be larger, but not the other half.
            let (left, top) = found.middle();
            assert!(
                (left < 0.5) == (x < 0.5) && (top < 0.5) == (y < 0.5),
                "{found:?}"
            );
            let across = found.x..found.x + found.width;
            let down = found.y..found.y + found.height;
            assert!(across.contains(&x) && down.contains(&y), "{found:?}");
        }
        assert!(find(b"not a picture").is_err());
    }

    #[test]
    fn places_are_counted_from_the_top_and_stay_inside() {
        let part = |x: f64, y, width, height| {
            let mut found = CGRect::ZERO;
            (found.origin.x, found.origin.y) = (x, y);
            (found.size.width, found.size.height) = (width, height);
            Subject::new(found, false)
        };
        let low = part(-0.1, 0.0, 0.5, 0.25);
        assert_eq!((low.x, low.y, low.height), (0.0, 0.75, 0.25));
        assert!((low.width - 0.4).abs() < 1e-9);
        let both = low.with(part(0.5, 0.5, 0.25, 0.5));
        assert_eq!(
            (both.x, both.y, both.width, both.height),
            (0.0, 0.0, 0.75, 1.0)
        );
        assert_eq!(both.middle(), (0.375, 0.5));
    }
}
