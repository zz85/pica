//! One photo comes forward from the timeline, and then those that were taken around
//! the same time look out from behind it. Nothing else moves, unlike with the lens.

use crate::layout::Area;

/// How large it gets, in points.
pub const LARGE: f64 = 240.0;
/// Others belong to it if they're at most this far apart, in milliseconds.
const AROUND: i64 = 10 * 60_000;
/// How many of them there can be on each side, and how large they are.
const SIZES: [f64; 2] = [0.8, 0.62];
/// How much of them can be seen.
const OUT: f64 = 0.52;
/// Seconds it takes to come forward, to stay before the others come, for those to
/// come, and for all of it to go.
const COME: f64 = 0.2;
const STAY: f64 = 0.35;
const FAN: f64 = 0.28;
const GO: f64 = 0.13;

#[derive(Clone, Copy, Debug)]
pub struct Popover {
    pub photo: u32,
    /// In seconds.
    age: f64,
    /// Goes from 1 to 0 once the mouse is somewhere else.
    here: f64,
}

impl Popover {
    pub fn new(photo: u32) -> Self {
        let (age, here) = (0.0, 1.0);
        Self { photo, age, here }
    }

    /// Returns whether there's more to come.
    pub fn tick(&mut self, seconds: f64, wanted: bool) -> bool {
        self.age += seconds;
        let more = if wanted { seconds } else { -seconds };
        self.here = (self.here + more / GO).clamp(0.0, 1.0);
        match wanted {
            true => self.here < 1.0 || self.age < STAY + FAN,
            false => self.here > 0.0,
        }
    }

    pub fn is_gone(&self) -> bool {
        self.here == 0.0
    }

    /// How far it has come forward. For a moment, that's a little more than all.
    pub fn out(&self) -> f64 {
        spring(self.age / COME) * self.here
    }

    /// The same for those behind it.
    pub fn others_out(&self) -> f64 {
        spring((self.age - STAY) / FAN) * self.here
    }
}

/// Goes a little too far, and comes back.
fn spring(part: f64) -> f64 {
    const MORE: f64 = 1.1;
    let left = part.clamp(0.0, 1.0) - 1.0;
    1.0 + (MORE + 1.0) * left.powi(3) + MORE * left.powi(2)
}

/// Where the middle of a photo of some shape is while it comes out of its place on
/// the timeline.
pub fn front(slot: Area, shape: f64, large: f64, out: f64) -> Area {
    let (x, y) = slot.middle();
    let mix = |from: f64, to: f64| from + (to - from) * out;
    let width = mix(slot.width, large * shape.sqrt());
    let height = mix(slot.height, large / shape.sqrt());
    around(x, y, width, height)
}

/// Which photos belong to one, given when all of them were taken: those before it in
/// the list, and those after it. The nearest are first.
pub fn others(taken: &[i64], position: u32) -> [Vec<u32>; 2] {
    let at = position as usize;
    let near = |other: &usize| taken[at].abs_diff(taken[*other]) <= AROUND as u64;
    let few = SIZES.len();
    let before = (0..at).rev().take(few).take_while(near);
    let after = (at + 1..taken.len()).take(few).take_while(near);
    [
        before.map(|at| at as u32).collect(),
        after.map(|at| at as u32).collect(),
    ]
}

/// Where the photos on one side are, given their shapes. The nearest is first.
pub fn behind(front: Area, side: f64, shapes: &[f64], out: f64) -> Vec<Area> {
    let (x, y) = front.middle();
    let mut edge = front.width / 2.0;
    let one = |(size, shape): (&f64, &f64)| {
        let size = size * (0.6 + 0.4 * out);
        // Whatever shape it has, it's behind the photo.
        let height = (front.height * size).min(front.width * 1.2 * size / shape);
        let width = height * shape;
        edge += width * OUT;
        around(x + side * (edge - width / 2.0) * out, y, width, height)
    };
    SIZES.iter().zip(shapes).map(one).collect()
}

fn around(x: f64, y: f64, width: f64, height: f64) -> Area {
    Area {
        x: x - width / 2.0,
        y: y - height / 2.0,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_springs_forward_then_the_others_do_and_all_of_it_goes() {
        let mut one = Popover::new(7);
        let (mut most, mut frames) = (0.0f64, 0);
        assert_eq!(one.out(), 0.0);
        while one.tick(0.008, true) {
            frames += 1;
            most = most.max(one.out());
            assert!(one.others_out() < 0.01 || one.out() > 0.99);
        }
        assert!((60..100).contains(&frames), "{frames}");
        assert!(most > 1.01 && most < 1.1, "{most}");
        assert_eq!((one.out(), one.others_out()), (1.0, 1.0));
        while one.tick(0.008, false) {
            assert!(!one.is_gone());
        }
        assert!(one.is_gone() && one.out() == 0.0);
    }

    #[test]
    fn others_look_out_on_both_sides() {
        const MINUTE: i64 = 60_000;
        let taken = [90, 71, 65, 62, 60, 40].map(|at| at * MINUTE);
        assert_eq!(others(&taken, 3), [vec![2, 1], vec![4]]);
        assert_eq!(others(&taken, 0), [Vec::<u32>::new(), Vec::new()]);
        assert_eq!(others(&taken, 5), [Vec::<u32>::new(), Vec::new()]);

        let slot = around(500.0, 500.0, 50.0, 50.0);
        assert_eq!(front(slot, 1.5, 240.0, 0.0), slot);
        for shape in [0.5, 1.0, 1.5, 3.0] {
            let front = front(slot, shape, 240.0, 1.0);
            assert!((front.width / front.height - shape).abs() < 1e-9);
            assert_eq!(front.middle(), (500.0, 500.0));
            for side in [-1.0, 1.0] {
                for shapes in [[1.5, 0.67], [0.5, 2.5]] {
                    // How far the one before it reaches.
                    let mut reach = front.width / 2.0;
                    for area in behind(front, side, &shapes, 1.0) {
                        let far = side * (area.middle().0 - 500.0) + area.width / 2.0;
                        let seen = (far - reach) / area.width;
                        assert!((seen - OUT).abs() < 1e-9, "{seen}");
                        assert!(area.height < front.height);
                        reach = far;
                    }
                }
            }
        }
    }
}
