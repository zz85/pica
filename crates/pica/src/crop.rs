//! Cropping and straightening: where the photo and the crop are on screen, and
//! what dragging does. Lengths on screen are pixels.

use pica_edit::{Crop, Frame};
use pica_grid::Area;

/// How close to a handle counts, in points.
pub const REACH: f64 = 12.0;
/// The smallest crop that can be dragged to, on screen.
const LEAST: f64 = 24.0;

/// While cropping, all of the photo is in view. It's turned around its middle,
/// and the crop is an upright rectangle on top of it.
#[derive(Clone, Copy, Debug)]
pub struct CropView {
    frame: Frame,
    /// Size of the original.
    photo: (u32, u32),
    /// The photo's middle on screen.
    middle: (f64, f64),
    /// Screen pixels per photo pixel.
    scale: f64,
}

/// What is being dragged: an edge or corner, as -1, 0 or 1 across and down.
/// The middle moves all of it.
pub type Handle = (i8, i8);

impl CropView {
    pub fn new(frame: Frame, photo: (u32, u32), area: Area, margin: f64) -> Self {
        let (width, height) = frame.turned(photo);
        let (width, height) = (width as f64, height as f64);
        let (sin, cos) = (frame.angle as f64).to_radians().sin_cos();
        let (sin, cos) = (sin.abs(), cos.abs());
        let around = (cos * width + sin * height, sin * width + cos * height);
        let room = |length: f64| (length - 2.0 * margin).max(1.0);
        Self {
            frame,
            photo,
            middle: (area.x + area.width / 2.0, area.y + area.height / 2.0),
            scale: (room(area.width) / around.0).min(room(area.height) / around.1),
        }
    }

    fn turned(&self) -> (f64, f64) {
        let (width, height) = self.frame.turned(self.photo);
        (width as f64, height as f64)
    }

    /// From a step in the photo to one on screen.
    fn turn(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sin, cos) = (self.frame.angle as f64).to_radians().sin_cos();
        (cos * x - sin * y, sin * x + cos * y)
    }

    fn turn_back(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sin, cos) = (self.frame.angle as f64).to_radians().sin_cos();
        (cos * x + sin * y, cos * y - sin * x)
    }

    /// Where the crop is on screen.
    pub fn rect(&self) -> Area {
        let (width, height) = self.turned();
        let crop = self.frame.fitted(self.photo);
        let from_middle = (
            (crop.x as f64 - 0.5) * width,
            (crop.y as f64 - 0.5) * height,
        );
        let (x, y) = self.turn(from_middle);
        let size = (
            crop.width as f64 * width * self.scale,
            crop.height as f64 * height * self.scale,
        );
        Area {
            x: self.middle.0 + x * self.scale - size.0 / 2.0,
            y: self.middle.1 + y * self.scale - size.1 / 2.0,
            width: size.0,
            height: size.1,
        }
    }

    /// The crop that a rectangle on screen stands for.
    pub fn crop(&self, rect: Area) -> Crop {
        let (width, height) = self.turned();
        let middle = (
            (rect.x + rect.width / 2.0 - self.middle.0) / self.scale,
            (rect.y + rect.height / 2.0 - self.middle.1) / self.scale,
        );
        let (x, y) = self.turn_back(middle);
        Crop {
            x: (0.5 + x / width) as f32,
            y: (0.5 + y / height) as f32,
            width: (rect.width / self.scale / width) as f32,
            height: (rect.height / self.scale / height) as f32,
        }
    }
}

/// What's at a point: a handle, or the inside of the crop.
pub fn handle_at(rect: Area, (x, y): (f64, f64), reach: f64) -> Option<Handle> {
    let side = |at: f64, start: f64, length: f64| {
        // The middle third stays free, however small the crop is.
        let reach = reach.min(length / 3.0);
        match at - start {
            d if d < -reach.max(4.0) || d > length + reach.max(4.0) => None,
            d if d < reach => Some(-1),
            d if d > length - reach => Some(1),
            _ => Some(0),
        }
    };
    Some((side(x, rect.x, rect.width)?, side(y, rect.y, rect.height)?))
}

/// The rectangle after dragging a handle by some distance. `shape` is the width
/// for each unit of height, if that's fixed.
pub fn dragged(from: Area, handle: Handle, (x, y): (f64, f64), shape: Option<f64>) -> Area {
    if handle == (0, 0) {
        return Area {
            x: from.x + x,
            y: from.y + y,
            ..from
        };
    }
    let mut width = (from.width + x * handle.0 as f64).max(LEAST);
    let mut height = (from.height + y * handle.1 as f64).max(LEAST);
    if let Some(shape) = shape {
        // The side that was dragged further decides.
        let wider = width / from.width > height / from.height;
        let by_width = match handle {
            (_, 0) => true,
            (0, _) => false,
            _ => wider,
        };
        if by_width {
            height = width / shape;
        } else {
            width = height * shape;
        }
    }
    // What's across from the handle stays in place.
    let start = |side: i8, start: f64, before: f64, after: f64| match side {
        -1 => start + before - after,
        0 => start + (before - after) / 2.0,
        _ => start,
    };
    Area {
        x: start(handle.0, from.x, from.width, width),
        y: start(handle.1, from.y, from.height, height),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: (u32, u32) = (4000, 3000);
    const AREA: Area = Area {
        x: 100.0,
        y: 50.0,
        width: 1000.0,
        height: 800.0,
    };

    fn near(a: Area, b: Area) -> bool {
        let close = |a: f64, b: f64| (a - b).abs() < 0.05;
        close(a.x, b.x) && close(a.y, b.y) && close(a.width, b.width) && close(a.height, b.height)
    }

    #[test]
    fn the_whole_photo_fits() {
        let view = CropView::new(Frame::default(), PHOTO, AREA, 20.0);
        let rect = view.rect();
        let whole = Area {
            x: 120.0,
            y: 90.0,
            width: 960.0,
            height: 720.0,
        };
        assert!(near(rect, whole), "{rect:?}");
        assert_eq!(view.crop(rect), Crop::default());
    }

    #[test]
    fn a_rectangle_on_screen_and_a_crop_are_the_same_thing() {
        let mut frame = Frame {
            turns: 1,
            flip: true,
            angle: 12.0,
            ..Default::default()
        };
        let view = CropView::new(frame, PHOTO, AREA, 20.0);
        let rect = Area {
            x: 480.0,
            y: 420.0,
            width: 160.0,
            height: 110.0,
        };
        frame.crop = view.crop(rect);
        assert!(frame.fits(PHOTO));
        let again = CropView::new(frame, PHOTO, AREA, 20.0).rect();
        assert!(near(again, rect), "{again:?}");
    }

    #[test]
    fn handles_are_at_the_edges() {
        let rect = Area {
            x: 100.0,
            y: 100.0,
            width: 300.0,
            height: 200.0,
        };
        let at = |x, y| handle_at(rect, (x, y), 12.0);
        assert_eq!(at(100.0, 100.0), Some((-1, -1)));
        assert_eq!(at(405.0, 200.0), Some((1, 0)));
        assert_eq!(at(250.0, 295.0), Some((0, 1)));
        assert_eq!(at(250.0, 200.0), Some((0, 0)));
        assert_eq!((at(80.0, 200.0), at(250.0, 320.0)), (None, None));
    }

    #[test]
    fn dragging_keeps_the_other_side_in_place() {
        let rect = Area {
            x: 100.0,
            y: 100.0,
            width: 300.0,
            height: 200.0,
        };
        let moved = dragged(rect, (0, 0), (10.0, -5.0), Some(1.0));
        assert_eq!((moved.x, moved.y, moved.width), (110.0, 95.0, 300.0));
        let corner = dragged(rect, (-1, -1), (50.0, 20.0), None);
        assert_eq!((corner.x, corner.y), (150.0, 120.0));
        assert_eq!((corner.width, corner.height), (250.0, 180.0));
        // A fixed shape holds, whichever way it goes.
        for handle in [(1, 1), (-1, 1), (1, 0), (0, -1)] {
            let after = dragged(rect, handle, (-30.0, 12.0), Some(1.5));
            assert!((after.width / after.height - 1.5).abs() < 1e-9);
        }
        // It never turns inside out.
        assert_eq!(dragged(rect, (1, 0), (-900.0, 0.0), None).width, LEAST);
    }
}
