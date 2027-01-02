//! Pictures of videos in the form that systems decode them into and compress them from: how
//! bright each pixel is, and then the colors at half the size.

use anyhow::{Context, Result, ensure};
use pica_edit::{
    color::{decode, encode},
    elsewhere::{Colors, Surface, for_everyone},
};
use rayon::prelude::*;
use std::sync::LazyLock;

/// What the pictures of a video are like once they're decoded.
pub struct Format {
    pub stored: (u32, u32),
    /// Left, top, width and height.
    pub seen: [u32; 4],
    /// How many bytes there are from one line to the next, if that's known.
    pub row: Option<usize>,
    /// Two bytes for each number.
    pub deep: bool,
    pub colors: Colors,
    /// How wide each of its pixels is, for one that's as high.
    pub wide: f64,
}

impl Format {
    /// How large it is to be shown, after so many quarters of a turn.
    pub fn size(&self, turns: u8) -> (u32, u32) {
        let [_, _, width, height] = self.seen;
        let width = (width as f64 * self.wide).round() as u32;
        match turns % 2 {
            0 => (width, height),
            _ => (height, width),
        }
    }

    /// How many bytes one line needs.
    pub fn least(&self) -> usize {
        self.stored.0.next_multiple_of(2) as usize * if self.deep { 2 } else { 1 }
    }

    /// `lines` is how many of them there are in the first plane, if that's known.
    pub fn copy(&self, all: &[u8], row: usize, lines: Option<usize>, turns: u8) -> Result<Surface> {
        let (needed, height) = (self.least(), self.stored.1 as usize);
        ensure!(row >= needed, "its pictures are stored in some other way");
        let colors = lines.unwrap_or((all.len() / row * 2 / 3).max(height));
        let half = height.div_ceil(2);
        let mut bytes = Vec::with_capacity(needed * (height + half));
        for line in (0..height).chain(colors..colors + half) {
            let line = all.get(line * row..line * row + needed);
            bytes.extend_from_slice(line.context("a picture is too short")?);
        }
        Ok(Surface {
            bytes,
            row: needed,
            stored: self.stored,
            seen: self.seen,
            deep: self.deep,
            turns,
            colors: self.colors,
        })
    }
}

/// How much light each number is, and the other way round for this many steps.
static LIGHT: LazyLock<[f32; 256]> =
    LazyLock::new(|| std::array::from_fn(|at| decode(at as f32 / 255.0)));
const STEPS: usize = 8192;
static NUMBERS: LazyLock<Vec<f32>> = LazyLock::new(|| {
    let all = 0..=STEPS;
    all.map(|at| encode(at as f32 / STEPS as f32)).collect()
});

/// Turns blue, green and red of Display P3 into what's compressed, in colors that every
/// screen can show. `row` is how many bytes there are from one line to the next in that.
pub fn convert(from: &[u8], width: usize, height: usize, row: usize, to: &mut [u8]) {
    let (bright, colorful) = to.split_at_mut(row * height);
    let (light, numbers) = (&*LIGHT, &*NUMBERS);
    let lines = bright
        .par_chunks_mut(2 * row)
        .zip(colorful.par_chunks_mut(row));
    lines.enumerate().for_each(|(pair, (bright, colorful))| {
        let mut last = ([0; 3], [0.0; 3]);
        for x in (0..width).step_by(2) {
            let mut sum = [0.0; 2];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let at = ((2 * pair + dy) * width + x + dx) * 4;
                let pixel = [from[at + 2], from[at + 1], from[at]];
                // Most are the same as the one before.
                if pixel != last.0 {
                    let seen = for_everyone(pixel.map(|c| light[c as usize]));
                    let [r, g, b] = seen.map(|c| numbers[(c * STEPS as f32 + 0.5) as usize]);
                    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    last = (pixel, [y, (b - y) / 1.8556, (r - y) / 1.5748]);
                }
                let [y, u, v] = last.1;
                bright[dy * row + x + dx] = (16.0 + 219.0 * y).round() as u8;
                (sum[0], sum[1]) = (sum[0] + u, sum[1] + v);
            }
            for (to, sum) in colorful[x..x + 2].iter_mut().zip(sum) {
                *to = (128.0 + 224.0 * sum / 4.0).round() as u8;
            }
        }
    });
}
