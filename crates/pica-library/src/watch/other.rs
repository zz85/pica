//! The same decoder that Pica has reads videos back.

use crate::{decoder::Film, movie::Movie};
use anyhow::{Result, ensure};
use pica_edit::Pixels;
use std::path::Path;

pub struct Watch {
    film: Film,
}

impl Watch {
    pub fn open(path: &Path) -> Result<Self> {
        let film = Film::open(path, &Movie::of(path)?)?;
        Ok(Self { film })
    }

    /// The next picture and when it comes, in seconds. Its colors are those of sRGB.
    pub fn picture(&mut self) -> Result<Option<(f64, Pixels)>> {
        let Some((at, picture)) = self.film.picture()? else {
            return Ok(None);
        };
        let surface = self.film.surface(picture)?;
        ensure!(!surface.deep && !surface.colors.full, "it has other colors");
        let [left, top, width, height] = surface.seen;
        let colorful = surface.row * surface.stored.1 as usize;
        let pixels = Pixels::from_fn(width, height, |x, y| {
            let (x, y) = ((x + left) as usize, (y + top) as usize);
            let number = |at: usize, from: f32, all: f32| (surface.bytes[at] as f32 - from) / all;
            let bright = number(y * surface.row + x, 16.0, 219.0);
            let at = colorful + y / 2 * surface.row + x / 2 * 2;
            let (u, v) = (number(at, 128.0, 224.0), number(at + 1, 128.0, 224.0));
            let green = bright - 0.1873 * u - 0.4681 * v;
            [bright + 1.5748 * v, green, bright + 1.8556 * u].map(|c| (c * 255.0).round() as u8)
        });
        Ok(Some((at, pixels)))
    }
}
