//! Gets pictures into the size that models want.

use pica_edit::Pixels;
use rayon::prelude::*;

/// For each pixel of a line, where the ones it's made of begin, and how much each of
/// them counts.
fn weights(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = from as f32 / to as f32;
    // Each pixel is made of all that's near it, and not only of two when there are
    // more, or fine patterns would turn into something else.
    let reach = scale.max(1.0);
    let one = |at: usize| {
        let middle = (at as f32 + 0.5) * scale;
        let first = ((middle - reach).floor().max(0.0)) as usize;
        let last = ((middle + reach).ceil() as usize).min(from);
        let weight = |at: usize| (1.0 - (at as f32 + 0.5 - middle).abs() / reach).max(0.0);
        let mut all: Vec<f32> = (first..last).map(weight).collect();
        let sum: f32 = all.iter().sum();
        all.iter_mut().for_each(|weight| *weight /= sum);
        (first, all)
    };
    (0..to).map(one).collect()
}

/// Red, green and blue of a picture in another size, from 0 to 255.
pub fn fit(pixels: &Pixels, (width, height): (usize, usize)) -> Vec<[f32; 3]> {
    let (across, down) = (
        weights(pixels.width as usize, width),
        weights(pixels.height as usize, height),
    );
    let rows = pixels.rgba.par_chunks_exact(pixels.width as usize * 4);
    let narrow: Vec<Vec<[f32; 3]>> = rows
        .map(|row| {
            let row = row.as_chunks::<4>().0;
            let one = |(first, weights): &(usize, Vec<f32>)| {
                let mut sum = [0.0; 3];
                for (pixel, weight) in row[*first..].iter().zip(weights) {
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += f32::from(*value) * weight;
                    }
                }
                sum
            };
            across.iter().map(one).collect()
        })
        .collect();
    let mut all = Vec::with_capacity(width * height);
    for (first, weights) in &down {
        let start = all.len();
        all.resize(start + width, [0.0; 3]);
        for (row, weight) in narrow[*first..].iter().zip(weights) {
            for (sum, pixel) in all[start..].iter_mut().zip(row) {
                for (sum, value) in sum.iter_mut().zip(pixel) {
                    *sum += value * weight;
                }
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_picture_is_made_of_all_of_it() {
        // Lines of one pixel turn grey instead of black or white.
        let lines = Pixels::from_fn(512, 300, |x, _| [(x % 2 * 255) as u8, 80, 200]);
        for [r, g, b] in fit(&lines, (224, 224)) {
            assert!((r - 127.5).abs() < 25.0, "{r}");
            assert!((g - 80.0).abs() < 0.1 && (b - 200.0).abs() < 0.1);
        }
        let slope = Pixels::from_fn(100, 50, |x, y| [x as u8, y as u8, 0]);
        let small = fit(&slope, (10, 5));
        assert_eq!(small.len(), 50);
        assert!((small[0][0] - 4.5).abs() < 1.0 && (small[9][0] - 94.5).abs() < 1.0);
        assert!((small[40][1] - 44.5).abs() < 1.0);
        // The same size is the same picture.
        let same = fit(&slope, (100, 50));
        assert_eq!(same[7 * 100 + 31], [31.0, 7.0, 0.0]);
        // Larger is smooth.
        let large = fit(&slope, (200, 100));
        assert!((large[101][0] - 50.25).abs() < 0.1, "{:?}", large[101]);
    }
}
