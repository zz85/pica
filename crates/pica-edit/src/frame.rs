//! Which part of a photo is shown, and which way up.
//!
//! A photo is mirrored first, then turned by quarters, then straightened around
//! the middle of the crop, then cropped. All of it is one affine step from the
//! result back to the original, so pixels are only resampled once.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Frame {
    /// Quarter turns clockwise.
    pub turns: u8,
    /// Mirrored left to right.
    pub flip: bool,
    /// Degrees clockwise, on top of the turns.
    pub angle: f32,
    /// What the user asked for. See [`Frame::fitted`].
    pub crop: Crop,
}

/// Straightening goes this far either way.
pub const MOST_ANGLE: f32 = 45.0;

/// Center and size, as parts of the turned photo's width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            width: 1.0,
            height: 1.0,
        }
    }
}

/// Takes places in the result, from 0 to 1, to places in the original.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub right: [f32; 2],
    pub down: [f32; 2],
    pub origin: [f32; 2],
}

impl Affine {
    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.right[0] * x + self.down[0] * y + self.origin[0],
            self.right[1] * x + self.down[1] * y + self.origin[1],
        )
    }

    /// The other way round: takes a place in the original to the one in the result, which
    /// may be outside of that.
    pub fn undo(&self, x: f32, y: f32) -> (f32, f32) {
        let ([a, c], [b, d]) = (self.right, self.down);
        let (x, y) = (x - self.origin[0], y - self.origin[1]);
        let whole = a * d - b * c;
        ((d * x - b * y) / whole, (a * y - c * x) / whole)
    }
}

impl Frame {
    /// Turns what's on screen a quarter clockwise.
    pub fn turn_right(&mut self) {
        self.turns = (self.turns + 1) % 4;
        let c = self.crop;
        self.crop = Crop {
            x: 1.0 - c.y,
            y: c.x,
            width: c.height,
            height: c.width,
        };
    }

    pub fn turn_left(&mut self) {
        for _ in 0..3 {
            self.turn_right();
        }
    }

    /// Mirrors what's on screen left to right.
    pub fn mirror(&mut self) {
        self.flip = !self.flip;
        self.turns = (4 - self.turns) % 4;
        self.angle = 0.0 - self.angle;
        self.crop.x = 1.0 - self.crop.x;
    }

    /// The photo's size after turning.
    pub fn turned(&self, (width, height): (u32, u32)) -> (f32, f32) {
        if self.turns.is_multiple_of(2) {
            (width as f32, height as f32)
        } else {
            (height as f32, width as f32)
        }
    }

    /// The crop, shrunk around its middle until its corners are inside the
    /// photo. Straightening back makes it grow again.
    pub fn fitted(&self, photo: (u32, u32)) -> Crop {
        let (width, height) = self.turned(photo);
        let c = &self.crop;
        let (x, y) = (c.x.clamp(0.0, 1.0) * width, c.y.clamp(0.0, 1.0) * height);
        let (half_width, half_height) = (c.width * width / 2.0, c.height * height / 2.0);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let reach = |a: f32, b: f32| (cos.abs() * a + sin.abs() * b).max(1e-6);
        let across = x.min(width - x) / reach(half_width, half_height);
        let along = y.min(height - y) / reach(half_height, half_width);
        let scale = across.min(along).min(1.0);
        Crop {
            x: x / width,
            y: y / height,
            width: c.width * scale,
            height: c.height * scale,
        }
    }

    /// Whether the whole crop is inside the photo.
    pub fn fits(&self, photo: (u32, u32)) -> bool {
        let c = &self.crop;
        let inside = (0.0..=1.0).contains(&c.x) && (0.0..=1.0).contains(&c.y);
        inside && self.fitted(photo).width >= c.width * 0.9999
    }

    /// Changes a crop that fits as far towards another one as it still does.
    pub fn crop_towards(&mut self, to: Crop, photo: (u32, u32)) {
        let start = self.crop;
        let at = |part: f32| {
            let mix = |a: f32, b: f32| a + (b - a) * part;
            Crop {
                x: mix(start.x, to.x),
                y: mix(start.y, to.y),
                width: mix(start.width, to.width),
                height: mix(start.height, to.height),
            }
        };
        let (mut good, mut bad) = (0.0, 1.0);
        self.crop = at(1.0);
        if self.fits(photo) {
            return;
        }
        for _ in 0..16 {
            let middle = (good + bad) / 2.0;
            self.crop = at(middle);
            if self.fits(photo) {
                good = middle;
            } else {
                bad = middle;
            }
        }
        self.crop = at(good);
    }

    /// The largest crop of a shape (width by height) around the same middle.
    pub fn crop_to(&mut self, shape: f32, photo: (u32, u32)) {
        let (width, height) = self.turned(photo);
        let c = self.crop;
        let area = (c.width * width * c.height * height).sqrt();
        let (w, h) = (area * shape.sqrt(), area / shape.sqrt());
        self.crop.width = w / width;
        self.crop.height = h / height;
        self.crop = self.fitted(photo);
    }

    /// Size of the result in the original's pixels.
    pub fn size(&self, photo: (u32, u32)) -> (u32, u32) {
        let (width, height) = self.turned(photo);
        let crop = self.fitted(photo);
        let pixels = |part: f32, all: f32| (part * all).round().max(1.0) as u32;
        (pixels(crop.width, width), pixels(crop.height, height))
    }

    pub fn to_original(&self, photo: (u32, u32)) -> Affine {
        let (width, height) = self.turned(photo);
        let crop = self.fitted(photo);
        let size = [crop.width * width, crop.height * height];
        self.area(photo, [0.0, 0.0], size)
    }

    /// Like [`to_original`](Self::to_original) for another part of the
    /// straightened photo: its middle, seen from that of the crop, and its size.
    /// In the original's pixels. It may reach outside of the photo.
    pub fn area(&self, photo: (u32, u32), middle: [f32; 2], [w, h]: [f32; 2]) -> Affine {
        let (width, height) = self.turned(photo);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let turn = |x: f32, y: f32| [(cos * x + sin * y) / width, (cos * y - sin * x) / height];
        let (right, down) = (turn(w, 0.0), turn(0.0, h));
        let middle = turn(middle[0], middle[1]);
        let origin = [
            self.crop.x.clamp(0.0, 1.0) + middle[0] - (right[0] + down[0]) / 2.0,
            self.crop.y.clamp(0.0, 1.0) + middle[1] - (right[1] + down[1]) / 2.0,
        ];
        let mut to = Affine {
            right,
            down,
            origin,
        };
        for _ in 0..self.turns % 4 {
            // Undoes a quarter turn: x comes from y, and y from the other end of x.
            to = Affine {
                right: [to.right[1], -to.right[0]],
                down: [to.down[1], -to.down[0]],
                origin: [to.origin[1], 1.0 - to.origin[0]],
            };
        }
        if self.flip {
            (to.right[0], to.down[0]) = (-to.right[0], -to.down[0]);
            to.origin[0] = 1.0 - to.origin[0];
        }
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: (u32, u32) = (4000, 3000);

    fn near(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
    }

    /// Where the photo's top left and top right corners end up in the original.
    fn corners(frame: &Frame) -> [(f32, f32); 2] {
        let to = frame.to_original(PHOTO);
        [to.apply(0.0, 0.0), to.apply(1.0, 0.0)]
    }

    #[test]
    fn turning_and_mirroring() {
        let mut frame = Frame::default();
        assert_eq!(corners(&frame), [(0.0, 0.0), (1.0, 0.0)]);
        frame.turn_right();
        // The bottom left goes to the top left.
        assert_eq!(corners(&frame), [(0.0, 1.0), (0.0, 0.0)]);
        assert_eq!(frame.size(PHOTO), (3000, 4000));
        frame.mirror();
        assert_eq!(corners(&frame), [(0.0, 0.0), (0.0, 1.0)]);
        frame.turn_right();
        assert_eq!(corners(&frame), [(1.0, 0.0), (0.0, 0.0)]);
        frame.turn_left();
        frame.turn_right();
        frame.mirror();
        assert_eq!(frame, Frame::default());
    }

    #[test]
    fn the_crop_stays_on_the_same_part_when_turning() {
        let mut frame = Frame {
            crop: Crop {
                x: 0.3,
                y: 0.4,
                width: 0.2,
                height: 0.3,
            },
            angle: 5.0,
            ..Default::default()
        };
        let middle = |frame: &Frame| frame.to_original(PHOTO).apply(0.5, 0.5);
        let there = frame.to_original(PHOTO);
        let (x, y) = there.apply(0.2, 0.9);
        assert!(near(there.undo(x, y), (0.2, 0.9)));
        for _ in 0..4 {
            assert!(near(middle(&frame), (0.3, 0.4)), "{frame:?}");
            frame.mirror();
            assert!(near(middle(&frame), (0.3, 0.4)), "{frame:?}");
            frame.mirror();
            frame.turn_right();
        }
        let start = frame.to_original(PHOTO).apply(0.1, 0.2);
        frame.mirror();
        // Mirrored, the same place is on the other side.
        assert!(near(frame.to_original(PHOTO).apply(0.9, 0.2), start));
    }

    #[test]
    fn straightening_never_shows_what_is_not_there() {
        for angle in [-45.0, -20.0, -1.0, 0.0, 3.0, 45.0] {
            for turns in 0..4 {
                for crop in [
                    (0.5, 0.5, 1.0, 1.0),
                    (0.8, 0.3, 0.4, 0.5),
                    (0.1, 0.9, 1.0, 1.0),
                ] {
                    let frame = Frame {
                        turns,
                        angle,
                        flip: turns == 2,
                        crop: Crop {
                            x: crop.0,
                            y: crop.1,
                            width: crop.2,
                            height: crop.3,
                        },
                    };
                    let to = frame.to_original(PHOTO);
                    let mut touches = false;
                    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                        let (x, y) = to.apply(x, y);
                        assert!((-1e-4..=1.0001).contains(&x), "{frame:?} {x}");
                        assert!((-1e-4..=1.0001).contains(&y), "{frame:?} {y}");
                        touches |= x.min(y) < 1e-3 || x.max(y) > 0.999;
                    }
                    assert!(touches || frame.fitted(PHOTO).width == crop.2, "{frame:?}");
                }
            }
        }
        // Pixels stay square: a step right is as long as a step down.
        let frame = Frame {
            angle: 10.0,
            ..Default::default()
        };
        let (to, size) = (frame.to_original(PHOTO), frame.size(PHOTO));
        let length = |v: [f32; 2], n: u32| (v[0] * 4000.0).hypot(v[1] * 3000.0) / n as f32;
        assert!((length(to.right, size.0) - 1.0).abs() < 1e-3);
        assert!((length(to.down, size.1) - 1.0).abs() < 1e-3);
        // Clockwise: going right in the result goes up in the original.
        assert!(to.right[1] < 0.0);
    }

    #[test]
    fn areas_line_up_with_the_result() {
        let frame = Frame {
            turns: 3,
            flip: true,
            angle: 7.0,
            crop: Crop {
                x: 0.6,
                y: 0.45,
                width: 0.3,
                height: 0.4,
            },
        };
        let (width, height) = frame.size(PHOTO);
        let (w, h) = (width as f32, height as f32);
        // Twice as large, and moved up by half of its height.
        let area = frame.area(PHOTO, [0.0, -h / 2.0], [2.0 * w, 2.0 * h]);
        let to = frame.to_original(PHOTO);
        for (x, y) in [(0.0, 0.0), (1.0, 1.0), (0.3, 0.8)] {
            let inside = area.apply(0.25 + x / 2.0, 0.5 + y / 2.0);
            assert!(
                near(inside, to.apply(x, y)),
                "{inside:?} {:?}",
                to.apply(x, y)
            );
        }
    }

    #[test]
    fn a_crop_stops_at_the_edge() {
        let mut frame = Frame {
            angle: 5.0,
            crop: Crop {
                width: 0.5,
                height: 0.5,
                ..Default::default()
            },
            ..Default::default()
        };
        let small = Crop {
            x: 0.55,
            ..frame.crop
        };
        frame.crop_towards(small, PHOTO);
        assert_eq!(frame.crop, small);
        frame.crop_towards(Crop { x: 2.0, ..small }, PHOTO);
        assert!(frame.fits(PHOTO) && frame.crop.x > 0.7 && frame.crop.x < 0.75);
        frame.crop.x += 0.01;
        assert!(!frame.fits(PHOTO));
    }

    #[test]
    fn cropping_to_a_shape() {
        let mut frame = Frame::default();
        frame.crop_to(1.0, PHOTO);
        assert_eq!(frame.size(PHOTO), (3000, 3000));
        frame.turn_right();
        frame.crop_to(16.0 / 9.0, PHOTO);
        let (width, height) = frame.size(PHOTO);
        assert!((width as f32 / height as f32 - 16.0 / 9.0).abs() < 0.01 && width <= 3000);
    }
}
