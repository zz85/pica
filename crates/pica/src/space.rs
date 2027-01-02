//! Photos in space: how one makes way for the next in a slideshow, and how they stand
//! in a row. The screen is where a photo is while nothing happens to it.
//!
//! How far a photo is from its turn says where it is: 0 is the one that's up, 1 the
//! next, and -1 the one before.

use pica_edit::{Place, Tilt};
use pica_grid::Area;
use std::f64::consts::{PI, TAU};

/// How far the eye is from the screen, in widths of the screen.
pub const EYE: f64 = 1.6;
/// The part of the screen that a photo standing in a row can take.
const STANDS: (f64, f64) = (0.52, 0.64);
/// Where the floor below them is.
const FLOOR: f64 = 0.8;
/// How much of a photo the floor shows.
pub const SHINE: f64 = 0.45;
/// How many stand on each side of the one that's up.
pub const BESIDE: usize = 5;

/// The way from one photo to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Photos swing by, like those on a carousel seen from inside.
    Swing,
    /// They're on the sides of a cube.
    Cube,
    /// The next one is on the back of the last.
    Flip,
    /// All of them stand in a row.
    Row,
}

/// Where the middle of a photo is, and how it's turned.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    /// To the right of where it would be on the screen, and behind that, in widths of
    /// the screen.
    right: f64,
    back: f64,
    /// Around a line from top to bottom, in radians. The right side goes away first.
    turn: f64,
    light: f64,
}

impl Way {
    /// `wide` is how wide the photo is, and the other one that's there.
    fn pose(self, from: f64, wide: (f64, f64)) -> Pose {
        let far = from.abs();
        // Between two photos, there's some more room.
        let between = (PI * far).sin().abs();
        match self {
            Self::Swing => Pose {
                right: from * (0.6 + 0.8 * far),
                back: 0.55 * far,
                turn: -from * TAU / 6.0,
                light: 1.0 - 0.6 * far.min(1.0),
            },
            Self::Cube => {
                let turn = from * TAU / 4.0;
                // It's as deep as the other one is wide, so that they meet at an edge.
                let (own, other) = (wide.0 / 2.0, wide.1 / 2.0);
                let middle = other + (own - other) * far.min(1.0);
                Pose {
                    right: other * turn.sin(),
                    back: middle - other * turn.cos() + 0.3 * between,
                    turn,
                    light: 1.0 - 0.75 * far.min(1.0),
                }
            }
            Self::Flip => Pose {
                right: 0.0,
                back: 0.4 * between,
                turn: from * TAU / 2.0,
                light: 1.0 - 0.6 * between,
            },
            Self::Row => {
                let near = from.clamp(-1.0, 1.0);
                let (first, others) = (near.abs(), from - near);
                Pose {
                    right: 0.41 * near + 0.115 * others,
                    back: 0.36 * first + 0.03 * others.abs(),
                    turn: -near * TAU / 5.2,
                    light: (1.0 - 0.45 * first - 0.12 * others.abs()).max(0.0),
                }
            }
        }
    }

    /// Where to draw a photo that has this area when it's up. `other` is how wide the
    /// one is that makes way for it, or the other way round. None if it can't be seen.
    pub fn place(
        self,
        area: Area,
        other: f64,
        from: f64,
        screen: Area,
        target: (u32, u32),
        light: f64,
    ) -> Option<Place> {
        let wide = screen.width;
        let pose = self.pose(from, (area.width / wide, other / wide));
        let (sin, cos) = pose.turn.sin_cos();
        // Whether the eye is in front of it. The middle of each is that of the screen.
        let (right, back) = (pose.right * wide, pose.back * wide);
        let away = EYE * wide;
        if cos * (away + back) - sin * right <= 0.0 || pose.light * light <= 0.0 {
            return None;
        }
        let at = [area.x + right, area.y, area.width, area.height];
        let (x, y) = screen.middle();
        let tilt = Tilt {
            right: [cos as f32, 0.0, sin as f32],
            down: [0.0, 1.0, 0.0],
            back: back as f32,
            eye: [x as f32, y as f32, away as f32],
            light: (pose.light * light) as f32,
            mirror: if self == Self::Row { SHINE as f32 } else { 0.0 },
        };
        Some(Place {
            tilt: Some(tilt),
            ..Place::new(at.map(|v| v as f32), target)
        })
    }
}

/// Where a photo of this size stands when it's up.
pub fn standing((width, height): (f64, f64), (across, down): (f64, f64)) -> Area {
    let scale = (across * STANDS.0 / width).min(down * STANDS.1 / height);
    let (width, height) = (width * scale, height * scale);
    Area {
        x: (across - width) / 2.0,
        y: down * FLOOR - height,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 1440.0,
        height: 900.0,
    };
    const WAYS: [Way; 4] = [Way::Swing, Way::Cube, Way::Flip, Way::Row];

    /// The corners of a photo on the screen: at the top left, top right, bottom left
    /// and bottom right.
    fn corners(way: Way, from: f64) -> Option<[(f64, f64); 4]> {
        corners_of(way, from, (1440.0, 1440.0))
    }

    /// The same for a photo this wide, and with one that wide.
    fn corners_of(way: Way, from: f64, (wide, other): (f64, f64)) -> Option<[(f64, f64); 4]> {
        let area = Area {
            x: (1440.0 - wide) / 2.0,
            width: wide,
            ..SCREEN
        };
        let place = way.place(area, other, from, SCREEN, (1440, 900), 1.0)?;
        let tilt = place.tilt.unwrap();
        let (x, y) = (place.x + place.width / 2.0, place.y + place.height / 2.0);
        let corner = |(right, down): (f32, f32)| {
            let step = [right * place.width / 2.0, down * place.height / 2.0];
            let [x, y, z] = [0, 1, 2]
                .map(|i| [x, y, tilt.back][i] + step[0] * tilt.right[i] + step[1] * tilt.down[i]);
            let near = tilt.eye[2] / (tilt.eye[2] + z);
            assert!(near > 0.0 && near < 1.5, "{way:?} {from} comes too close");
            let to = |at: f32, eye: f32| (eye + (at - eye) * near) as f64;
            (to(x, tilt.eye[0]), to(y, tilt.eye[1]))
        };
        Some([(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(corner))
    }

    #[test]
    fn photos_come_and_go_without_a_jump() {
        for way in WAYS {
            // The one that's up is where it always is.
            let up = way
                .place(SCREEN, 900.0, 0.0, SCREEN, (1440, 900), 1.0)
                .unwrap();
            assert_eq!((up.x, up.y, up.width), (0.0, 0.0, 1440.0));
            let tilt = up.tilt.unwrap();
            assert_eq!((tilt.right, tilt.back), ([1.0, 0.0, 0.0], 0.0));
            assert_eq!(tilt.light, 1.0);
            let mut last = corners(way, 0.0);
            for step in 1..=400 {
                for side in [-1.0, 1.0] {
                    let from = side * step as f64 / 400.0;
                    let (here, there) = (corners(way, from), corners(way, -from));
                    // Both sides are the same, but for left and right.
                    assert_eq!(here.is_some(), there.is_some(), "{way:?} {from}");
                    let both = here.zip(there).into_iter();
                    for (a, b) in both.flat_map(|(a, b)| [(a[0], b[1]), (a[2], b[3])]) {
                        let gap = (a.0 + b.0 - 1440.0).abs() + (a.1 - b.1).abs();
                        assert!(gap < 0.1, "{way:?} {from} {a:?} {b:?}");
                    }
                }
                let here = corners(way, step as f64 / 400.0);
                for (a, b) in here
                    .zip(last)
                    .into_iter()
                    .flat_map(|(a, b)| a.into_iter().zip(b))
                {
                    let jump = (a.0 - b.0).hypot(a.1 - b.1);
                    assert!(jump < 20.0, "{way:?} {step}: {jump}");
                }
                last = here;
            }
        }
    }

    #[test]
    fn nothing_is_left_of_the_last_photo() {
        for way in [Way::Swing, Way::Cube, Way::Flip] {
            for from in [-1.0, 1.0] {
                let gone = corners(way, from).is_none_or(|corners| {
                    let xs = corners.map(|corner| corner.0);
                    xs.iter().all(|x| *x < 0.0) || xs.iter().all(|x| *x > 1440.0)
                });
                assert!(gone, "{way:?} {:?}", corners(way, from));
            }
        }
        // Two sides of a cube meet at an edge, and never cover each other. They needn't
        // be equally wide.
        let sizes = [(1440.0, 1440.0), (600.0, 1440.0), (1300.0, 500.0)];
        let steps = (1..20).flat_map(|step| sizes.map(|size| (step as f64 / 20.0, size)));
        for (from, (a, b)) in steps {
            let next = corners_of(Way::Cube, from, (a, b));
            let last = corners_of(Way::Cube, from - 1.0, (b, a));
            if let Some((next, last)) = next.zip(last) {
                let gap = (next[0].0 - last[1].0).abs() + (next[0].1 - last[1].1).abs();
                assert!(gap < 0.5, "{from} {next:?} {last:?}");
            }
        }
        // Of the two on a card, there's always one.
        for step in 1..20 {
            let from = step as f64 / 20.0 + 0.001;
            let seen = [from, from - 1.0].map(|from| corners(Way::Flip, from).is_some());
            assert_eq!(seen.iter().filter(|seen| **seen).count(), 1, "{from}");
        }
    }

    #[test]
    fn a_row_stands_on_one_floor() {
        for size in [(3000.0, 2000.0), (2000.0, 3000.0), (9000.0, 1000.0)] {
            let area = standing(size, (1440.0, 900.0));
            assert!((area.y + area.height - 720.0).abs() < 1e-6);
            assert!((area.width / area.height - size.0 / size.1).abs() < 1e-6);
            assert!(area.y > 60.0 && area.width < 800.0, "{area:?}");
        }
        // The further away, the darker, from left to right in their order.
        let lights = |from| Way::Row.pose(from, (0.5, 0.5)).light;
        assert!(lights(1.0) > lights(2.0) && lights(2.0) > lights(4.0));
        let places: Vec<f64> = (-5..=5)
            .map(|from| Way::Row.pose(from as f64, (0.5, 0.5)).right)
            .collect();
        assert!(places.is_sorted());
    }
}
