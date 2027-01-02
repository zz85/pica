//! Finds what a photo is of, so that a slideshow keeps it in view.
//!
//! On a Mac, Apple's Vision looks for faces, and otherwise for what people would look at
//! first. It runs there and nothing it finds is kept. Elsewhere, it's the faces that
//! Pica's own model has found, if it may look for those.

use crate::vision;
use anyhow::Result;
use pica_models::Place;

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
    /// Those of some faces that matter, and what's between. People further away just
    /// happen to be there.
    pub(crate) fn of_people(faces: Vec<Self>) -> Option<Self> {
        let tallest = faces.iter().map(|face| face.height).fold(0.0, f64::max);
        let close = faces.into_iter().filter(|f| f.height > tallest * 0.4);
        close.reduce(Self::with)
    }

    /// Both of them, and what's between.
    pub(crate) fn with(self, other: Self) -> Self {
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

/// Looks at an encoded picture, which should be small. Takes some 10 ms, but much
/// longer the first time. Knows nothing about people but where they are. `faces` are those
/// that are known already, for systems that can't find them.
pub fn find(picture: &[u8], faces: &[Place]) -> Result<Option<Subject>> {
    vision::subject(picture, faces)
}

#[cfg(all(test, target_os = "macos"))]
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
            let found = find(&ball(x, y), &[]).unwrap().expect("there's a ball");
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
        assert!(find(b"not a picture", &[]).is_err());
    }
}
