//! Tells the light on a scene apart from its texture.
//!
//! Shadows, highlights and clarity need to know how bright the surroundings of a
//! pixel are, but without looking across an edge, or edges get halos. A guided
//! filter does that. It gives two numbers per area, which turn a pixel's own
//! brightness into that of its surroundings: `slope * brightness + offset`.
//! They vary slowly, so a small picture of them is enough for any size.

use crate::{
    Pixels,
    color::{decode, encode, luma},
};
use rayon::prelude::*;
use std::sync::LazyLock;

const LONGEST: usize = 384;
/// How far surroundings reach, as a part of the longest side.
const REACH: f32 = 0.03;
/// Differences larger than this are edges. In sRGB's curve.
const EDGE: f32 = 0.1;

pub struct Base {
    pub width: u32,
    pub height: u32,
    /// Slope and offset.
    pub values: Vec<[f32; 2]>,
}

impl Base {
    pub fn new(pixels: &Pixels) -> Self {
        let (width, height, brightness) = shrink(pixels);
        let radius = ((width.max(height) as f32 * REACH) as usize).max(1);
        let mean = |values: &[f32]| blur(values, width, height, radius);
        let average = mean(&brightness);
        let squares: Vec<f32> = brightness.iter().map(|v| v * v).collect();
        let slopes: Vec<f32> = mean(&squares)
            .iter()
            .zip(&average)
            .map(|(square, average)| {
                let variance = (square - average * average).max(0.0);
                variance / (variance + EDGE * EDGE)
            })
            .collect();
        let offsets: Vec<f32> = slopes
            .iter()
            .zip(&average)
            .map(|(slope, average)| average * (1.0 - slope))
            .collect();
        let values = mean(&slopes).into_iter().zip(mean(&offsets));
        Self {
            width: width as u32,
            height: height as u32,
            values: values.map(|(slope, offset)| [slope, offset]).collect(),
        }
    }
}

/// A small picture of how bright a photo is, in sRGB's curve.
fn shrink(pixels: &Pixels) -> (usize, usize, Vec<f32>) {
    static LINEAR: LazyLock<[f32; 256]> =
        LazyLock::new(|| std::array::from_fn(|i| decode(i as f32 / 255.0)));
    let linear = &*LINEAR;
    let (from_width, from_height) = (pixels.width as usize, pixels.height as usize);
    let scale = (from_width.max(from_height) as f32 / LONGEST as f32).max(1.0);
    let size = |length: usize| ((length as f32 / scale).round() as usize).max(1);
    let (width, height) = (size(from_width), size(from_height));
    // A few pixels from every area are enough.
    let step = ((scale / 4.0) as usize).max(1);
    let mut out = vec![0.0; width * height];
    out.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        let rows = y * from_height / height..((y + 1) * from_height / height).max(1);
        for (x, out) in row.iter_mut().enumerate() {
            let columns = x * from_width / width..((x + 1) * from_width / width).max(1);
            let (mut sum, mut count) = (0.0, 0.0);
            for row in rows.clone().step_by(step) {
                for column in columns.clone().step_by(step) {
                    let at = (row * from_width + column) * 4;
                    let c = [0, 1, 2].map(|c| linear[pixels.rgba[at + c] as usize]);
                    sum += encode(luma(c));
                    count += 1.0;
                }
            }
            *out = sum / count;
        }
    });
    (width, height, out)
}

/// Averages everything within a radius, in the same time for any radius.
fn blur(values: &[f32], width: usize, height: usize, radius: usize) -> Vec<f32> {
    let count = |at: usize, length: usize| {
        ((at + radius + 1).min(length) - at.saturating_sub(radius)) as f32
    };
    let mut rows = vec![0.0; values.len()];
    for (from, to) in values.chunks(width).zip(rows.chunks_mut(width)) {
        let mut sum: f32 = from[..radius.min(width)].iter().sum();
        for (x, to) in to.iter_mut().enumerate() {
            sum += from.get(x + radius).unwrap_or(&0.0);
            *to = sum / count(x, width);
            sum -= x.checked_sub(radius).map_or(0.0, |x| from[x]);
        }
    }
    let mut out = vec![0.0; values.len()];
    let mut sums = vec![0.0; width];
    let row = |y: usize| rows.chunks(width).nth(y);
    let change = |sums: &mut Vec<f32>, row: Option<&[f32]>, sign: f32| {
        let values = row.unwrap_or(&[]);
        sums.iter_mut()
            .zip(values)
            .for_each(|(sum, v)| *sum += sign * v);
    };
    (0..radius).for_each(|y| change(&mut sums, row(y), 1.0));
    for (y, to) in out.chunks_mut(width).enumerate() {
        change(&mut sums, row(y + radius), 1.0);
        let count = count(y, height);
        to.iter_mut()
            .zip(&sums)
            .for_each(|(to, sum)| *to = sum / count);
        change(&mut sums, y.checked_sub(radius).and_then(row), -1.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurring_averages_what_is_near() {
        let (width, height) = (9, 7);
        let values: Vec<f32> = (0..63).map(|i| ((i * 37) % 11) as f32).collect();
        for radius in [1, 3, 8, 20] {
            let blurred = blur(&values, width, height, radius);
            for y in 0..height {
                for x in 0..width {
                    let near = |a: usize, b: usize| a.abs_diff(b) <= radius;
                    let all: Vec<f32> = (0..63)
                        .filter(|i| near(i % width, x) && near(i / width, y))
                        .map(|i| values[i])
                        .collect();
                    let average = all.iter().sum::<f32>() / all.len() as f32;
                    assert!(
                        (blurred[y * width + x] - average).abs() < 1e-3,
                        "{radius} {x} {y}"
                    );
                }
            }
        }
    }

    #[test]
    fn surroundings_stop_at_an_edge() {
        // Dark on the left, bright on the right, with fine texture on both.
        let pixels = Pixels::from_fn(1200, 800, |x, y| {
            let texture = if (x / 7 + y / 7) % 2 == 0 { 6 } else { 0 };
            [if x < 600 { 50 } else { 200 } + texture; 3]
        });
        let base = Base::new(&pixels);
        assert_eq!((base.width, base.height), (384, 256));
        let at = |x: usize, brightness: u8| {
            let [slope, offset] = base.values[128 * 384 + x];
            slope * brightness as f32 / 255.0 + offset
        };
        // Far away and right beside the edge, the texture is gone but not the edge.
        for (x, own, around) in [
            (40, 56, 53),
            (187, 53, 53),
            (196, 203, 203),
            (340, 200, 203),
        ] {
            let got = at(x, own) * 255.0;
            assert!(
                (got - around as f32).abs() < 9.0,
                "{x}: {got} instead of {around}"
            );
        }
        assert!(base.values[128 * 384 + 40][0] < 0.05);
    }
}
