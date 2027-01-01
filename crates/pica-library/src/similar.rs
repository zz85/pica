//! Finds shots of the same thing, taken one after another.
//!
//! Each photo is boiled down to a sketch of 32 by 32 pixels. Two sketches are
//! compared at every small offset, so it doesn't matter if the camera moved a
//! bit, nor if the light changed, because only the pattern counts.

use pica_edit::Pixels;
use std::ops::Range;

const SIDE: usize = 32;
/// How far the camera may have moved, in pixels of a sketch.
const REACH: isize = 5;
/// From here on, two photos count as similar. See `library-bench similar`.
pub const ALIKE: f32 = 0.7;
/// Up to here, two photos are the same shot. See `library-bench similar`.
pub const SAME: f32 = 2.5;
/// Shots further apart than this were taken for another reason.
pub const PAUSE: i64 = 60_000;
/// Something else may have come between two shots, but not much.
pub const MISSES: usize = 2;
/// Looks at no more photos than this in each direction.
const MOST: usize = 40;

pub struct Sketch {
    /// Brightness, and how far the color is from grey in two directions.
    planes: [[f32; SIDE * SIDE]; 3],
    upright: bool,
}

impl Sketch {
    pub fn new(pixels: &Pixels) -> Self {
        let (width, height) = (pixels.width as usize, pixels.height as usize);
        // The average of each part, counting pixels on an edge for both sides, so
        // that the size of the picture makes no difference.
        let (across, down) = (shares(width), shares(height));
        let mut sums = [[0.0f32; 3]; SIDE * SIDE];
        for (y, &(row, above, below)) in down.iter().enumerate() {
            let mut line = [[0.0f32; 3]; SIDE + 1];
            let own = pixels.rgba[y * width * 4..][..width * 4].as_chunks::<4>().0;
            for (pixel, &(column, left, right)) in own.iter().zip(&across) {
                for (channel, value) in pixel[..3].iter().enumerate() {
                    line[column][channel] += *value as f32 * left;
                    line[column + 1][channel] += *value as f32 * right;
                }
            }
            for (column, sum) in line[..SIDE].iter().enumerate() {
                for (channel, sum) in sum.iter().enumerate() {
                    sums[row * SIDE + column][channel] += sum * above;
                    if below > 0.0 {
                        sums[(row + 1) * SIDE + column][channel] += sum * below;
                    }
                }
            }
        }
        let mut planes = [[0.0; SIDE * SIDE]; 3];
        for (at, [r, g, b]) in sums.into_iter().enumerate() {
            planes[0][at] = 0.25 * r + 0.65 * g + 0.1 * b;
            planes[1][at] = r - g;
            planes[2][at] = b - g;
        }
        Self {
            planes,
            upright: height > width,
        }
    }

    /// From 0 for nothing in common to 1 for the same picture.
    pub fn likeness(&self, other: &Self) -> f32 {
        if self.upright != other.upright {
            return 0.0;
        }
        let mut best = 0.0f32;
        for down in -REACH..=REACH {
            for across in -REACH..=REACH {
                best = best.max(self.likeness_at(other, across, down));
            }
        }
        best
    }

    /// How far apart brightness and colors are on average, out of 255. The same
    /// picture in another size stays below [`SAME`].
    pub fn difference(&self, other: &Self) -> f32 {
        if self.upright != other.upright {
            return f32::MAX;
        }
        let pairs = self.planes.iter().flatten();
        let pairs = pairs.zip(other.planes.iter().flatten());
        let sum: f32 = pairs.map(|(a, b)| (a - b) * (a - b)).sum();
        (sum / (3 * SIDE * SIDE) as f32).sqrt()
    }

    /// A number that is the same for the same picture in another size, except for
    /// a few bits: whether each of its largest patterns is strong or weak.
    pub fn hash(&self) -> u64 {
        /// Patterns from left to right, and as many from top to bottom.
        const PATTERNS: usize = 8;
        let wave = |pattern: usize, at: usize| {
            let turns = pattern as f32 * (at as f32 + 0.5) / SIDE as f32;
            (turns * std::f32::consts::PI).cos()
        };
        let waves: [[f32; SIDE]; PATTERNS] =
            std::array::from_fn(|pattern| std::array::from_fn(|at| wave(pattern, at)));
        let sum = |values: &[f32], wave: &[f32; SIDE]| -> f32 {
            values.iter().zip(wave).map(|(a, b)| a * b).sum()
        };
        let rows = self.planes[0].as_chunks::<SIDE>().0.iter();
        let across: Vec<[f32; PATTERNS]> = rows
            .map(|row| std::array::from_fn(|pattern| sum(row, &waves[pattern])))
            .collect();
        let mut found = [0.0f32; PATTERNS * PATTERNS];
        for (at, found) in found.iter_mut().enumerate() {
            let column: Vec<f32> = across.iter().map(|row| row[at % PATTERNS]).collect();
            *found = sum(&column, &waves[at / PATTERNS]);
        }
        // How bright all of it is says nothing.
        found[0] = 0.0;
        let mut sorted = found;
        sorted.sort_by(f32::total_cmp);
        let middle = sorted[sorted.len() / 2];
        let bits = found.iter().enumerate();
        bits.fold(0, |all, (at, value)| all | u64::from(*value > middle) << at)
    }

    /// The correlation of all planes together, for one offset.
    fn likeness_at(&self, other: &Self, across: isize, down: isize) -> f32 {
        let overlap = |by: isize| {
            let start = by.max(0) as usize;
            start..(SIDE as isize + by.min(0)) as usize
        };
        let (columns, rows) = (overlap(across), overlap(down));
        let count = (columns.len() * rows.len()) as f32;
        let (mut both, mut one, mut two) = (0.0, 0.0, 0.0);
        for (a, b) in self.planes.iter().zip(&other.planes) {
            let [mut sum_a, mut sum_b, mut ab, mut aa, mut bb] = [0.0f32; 5];
            for row in rows.clone() {
                let from = (row as isize - down) as usize * SIDE;
                let a = &a[row * SIDE + columns.start..row * SIDE + columns.end];
                let start = (from as isize + columns.start as isize - across) as usize;
                let b = &b[start..start + columns.len()];
                for (&a, &b) in a.iter().zip(b) {
                    sum_a += a;
                    sum_b += b;
                    ab += a * b;
                    aa += a * a;
                    bb += b * b;
                }
            }
            both += ab - sum_a * sum_b / count;
            one += aa - sum_a * sum_a / count;
            two += bb - sum_b * sum_b / count;
        }
        // Empty walls all look the same, so a pattern has to be there.
        let floor = count * 4.0;
        both / ((one + floor) * (two + floor)).sqrt()
    }
}

/// For each pixel of a line, which of the [`SIDE`] parts it's in, and how much it
/// adds to that part and the next.
fn shares(length: usize) -> Vec<(usize, f32, f32)> {
    let pixel = SIDE as f32 / length as f32;
    let share = |at: usize| {
        let (start, end) = (at as f32 * pixel, (at + 1) as f32 * pixel);
        let part = (start as usize).min(SIDE - 1);
        let edge = (part + 1) as f32;
        let over = if part + 1 < SIDE {
            (end - edge).max(0.0)
        } else {
            0.0
        };
        (part, pixel - over, over)
    };
    (0..length).map(share).collect()
}

/// Which photos around a position could be similar, going by when they were
/// taken.
pub fn nearby(at: usize, taken: &[i64]) -> Range<usize> {
    let close = |pair: &[i64]| (pair[0] - pair[1]).abs() <= PAUSE;
    let after = taken[at..].windows(2).take(MOST).take_while(|p| close(p));
    let end = at + 1 + after.count();
    let before = taken[..=at].windows(2).rev().take(MOST);
    at - before.take_while(|p| close(p)).count()..end
}

/// Which of some photos are similar to one of them. Goes from shot to shot, so
/// the first and the last may differ more.
pub fn alike(at: usize, sketches: &[Option<Sketch>]) -> Vec<usize> {
    let mut found = vec![at];
    let Some(start) = &sketches[at] else {
        return found;
    };
    let after: Vec<usize> = (at + 1..sketches.len()).collect();
    let before: Vec<usize> = (0..at).rev().collect();
    for direction in [after, before] {
        let (mut last, mut misses) = (start, 0);
        for next in direction {
            let Some(this) = &sketches[next] else {
                continue;
            };
            if start.likeness(this).max(last.likeness(this)) >= ALIKE {
                found.push(next);
                (last, misses) = (this, 0);
            } else {
                misses += 1;
                if misses > MISSES {
                    break;
                }
            }
        }
    }
    found.sort_unstable();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scene seen from a bit further along, with some noise.
    fn scene(kind: u32, across: u32, light: f32) -> Sketch {
        let hash = |x: u32, y: u32| {
            let n = (x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263)).wrapping_add(kind * 77);
            (n ^ (n >> 13)).wrapping_mul(1274126177) >> 24
        };
        Sketch::new(&Pixels::from_fn(600, 400, |x, y| {
            let block = hash((x + across) / 90, y / 90) as f32;
            let noise = (hash(x + kind + across * 7, y + 5000) % 16) as f32;
            let value = (block * 0.8 * light + noise).min(255.0) as u8;
            [value, value, value / 2]
        }))
    }

    #[test]
    fn a_moved_camera_or_other_light_still_shows_the_same() {
        let first = scene(1, 0, 1.0);
        assert!(first.likeness(&scene(1, 0, 1.0)) > 0.99);
        assert!(first.difference(&scene(1, 0, 1.0)) == 0.0);
        assert!(first.difference(&scene(1, 20, 1.0)) > SAME);
        assert!(first.likeness(&scene(1, 40, 1.0)) > 0.85);
        assert!(first.likeness(&scene(1, 20, 0.6)) > 0.85);
        assert!(first.likeness(&scene(2, 0, 1.0)) < 0.5);
        assert!(first.likeness(&scene(3, 0, 1.0)) < 0.5);
        // Nothing to see in either.
        let wall = |grey| Sketch::new(&Pixels::from_fn(60, 40, |_, _| [grey; 3]));
        assert!(wall(90).likeness(&wall(200)) < 0.1);
        let upright = Sketch::new(&Pixels::from_fn(40, 60, |_, y| [y as u8 * 4; 3]));
        assert_eq!(upright.likeness(&first), 0.0);
    }

    #[test]
    fn a_smaller_copy_has_nearly_the_same_hash() {
        let picture = |kind: f32, width: u32, height: u32| {
            Sketch::new(&Pixels::from_fn(width, height, |x, y| {
                let (x, y) = (x as f32 / width as f32, y as f32 / height as f32);
                let wave = (x * 9.0 * kind + y * 5.0).sin() * (y * 7.0 - x * kind * 3.0).cos();
                let value = (127.0 + 90.0 * wave) as u8;
                [value, value / 2 + 40, 255 - value]
            }))
        };
        let apart = |a: &Sketch, b: &Sketch| (a.hash() ^ b.hash()).count_ones();
        let first = picture(1.0, 900, 600);
        assert!(apart(&first, &picture(1.0, 451, 301)) <= 2);
        assert!(apart(&first, &picture(1.7, 900, 600)) > 12);
        // Half of the bits are set, so that they say as much as they can.
        assert!((24..=40).contains(&first.hash().count_ones()));
    }

    #[test]
    fn a_burst_is_found_with_something_in_between() {
        let shots = [
            Some(scene(5, 0, 1.0)),
            Some(scene(1, 0, 1.0)),
            Some(scene(1, 20, 1.0)),
            Some(scene(7, 0, 1.0)),
            None,
            // Too far from the first, but not from the one before.
            Some(scene(1, 40, 0.9)),
            Some(scene(1, 100, 0.9)),
            Some(scene(8, 0, 1.0)),
            Some(scene(9, 0, 1.0)),
            Some(scene(6, 0, 1.0)),
            Some(scene(1, 100, 0.9)),
        ];
        assert_eq!(alike(1, &shots), [1, 2, 5, 6]);
        assert_eq!(alike(5, &shots), [1, 2, 5, 6]);
        assert_eq!(alike(0, &shots), [0]);
        assert_eq!(alike(4, &shots), [4]);

        let taken = [900_000, 830_000, 820_000, 819_000, 700_000, 699_000];
        assert_eq!(nearby(2, &taken), 1..4);
        assert_eq!(nearby(0, &taken), 0..1);
        assert_eq!(nearby(5, &taken), 4..6);
        assert_eq!(nearby(100, &[5; 300]), 60..141);
    }
}
