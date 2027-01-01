//! Makes photos larger, with detail that plain scaling can't give them.

use crate::{files::UPSCALERS, pretend, runtime};
use anyhow::{Result, ensure};
use ort::{session::Session, value::Tensor};
use pica_edit::{Globe, Kind, LARGEST, Pixels};
use rayon::prelude::*;
use std::path::Path;

/// Width and height of what a model sees at once. The graphics card draws nothing else
/// while it's busy with one, so these are small.
const TILE: usize = 256;
/// What's only there on each side so that the model knows what's around the rest.
const MARGIN: usize = 24;
/// Pixels that a photo can have afterwards. Each takes four bytes, and as much again on
/// the graphics card.
const MOST: u64 = 1 << 27;
/// For those who have no graphics card that can do it.
const THREADS: usize = 6;

/// Ways to make a photo larger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Upscaler {
    /// Takes away noise and blocks, and draws fine detail.
    #[default]
    Restore,
    /// The same, for tiny photos.
    RestoreMore,
    /// Stays with what's there, and takes a tenth of the time.
    Careful,
}

impl Upscaler {
    pub const ALL: [Self; 3] = [Self::Restore, Self::RestoreMore, Self::Careful];

    /// What it's called on the disk. Others can't have this name later.
    pub fn id(self) -> &'static str {
        match self {
            Self::Restore => "nerve2",
            Self::RestoreMore => "nerve4",
            Self::Careful => "pulse2",
        }
    }

    pub fn of(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.id() == id)
    }

    /// How many times as wide and as high a photo becomes.
    pub fn times(self) -> u32 {
        match self {
            Self::Restore | Self::Careful => 2,
            Self::RestoreMore => 4,
        }
    }

    /// The size that a photo has afterwards. None if that would be too large to show.
    pub fn size(self, (width, height): (u32, u32)) -> Option<(u32, u32)> {
        let larger = |side: u32| side.checked_mul(self.times());
        let (width, height) = (larger(width)?, larger(height)?);
        let fits = width.max(height) <= LARGEST && u64::from(width) * u64::from(height) <= MOST;
        (fits && width.min(height) > 0).then_some((width, height))
    }
}

/// One way to make photos larger, ready to go. Without models, it only pretends to.
pub struct Enlarger {
    how: Upscaler,
    model: Option<Session>,
}

impl Enlarger {
    pub fn open(folder: &Path, how: Upscaler) -> Result<Self> {
        let names = match how {
            Upscaler::Restore | Upscaler::RestoreMore => ["H", "W"],
            Upscaler::Careful => ["height", "width"],
        };
        let file = UPSCALERS[how as usize].path(folder);
        let open = || runtime::open_for_pictures(&file, names, TILE, THREADS);
        let model = (!pretend::is_in(folder)).then(open).transpose()?;
        Ok(Self { how, model })
    }

    pub fn how(&self) -> Upscaler {
        self.how
    }

    /// Makes a photo larger. `go_on` hears how much is done, from 0 to 1, and can end it.
    pub fn enlarge(&mut self, photo: &Pixels, go_on: impl FnMut(f32) -> bool) -> Result<Pixels> {
        ensure!(
            self.how.size((photo.width, photo.height)).is_some(),
            "{} × {} pixels are too many for that",
            photo.width,
            photo.height
        );
        // The left and right edge of a map of everything are the same place.
        let round = Globe::of(photo).is_some_and(|globe| globe.kind == Kind::Map);
        let times = self.how.times() as usize;
        enlarge(photo, times, round, go_on, |tile| match &mut self.model {
            Some(model) => run(model, tile),
            None => Ok(pretend::upscale(&tile, TILE, times)),
        })
    }
}

fn run(model: &mut Session, tile: Vec<f32>) -> Result<Vec<f32>> {
    let input = Tensor::from_array(([1, 3, TILE, TILE], tile))?;
    let output = model.run(ort::inputs![input])?;
    let (_, values) = output[0].try_extract_tensor::<f32>()?;
    Ok(values.to_vec())
}

/// The pixel that stands for one that may be outside: what's at the other side if the
/// picture goes on there, or else what's in a mirror at the edge.
fn inside(at: isize, size: usize, round: bool) -> usize {
    let size = size as isize;
    if round {
        return at.rem_euclid(size) as usize;
    }
    let turn = (2 * size - 2).max(1);
    let at = at.rem_euclid(turn);
    at.min(turn - at).min(size - 1) as usize
}

/// Gives a photo to a model piece by piece. Pieces are all red, then all green and all
/// blue, from 0 to 1.
fn enlarge(
    photo: &Pixels,
    times: usize,
    round: bool,
    mut go_on: impl FnMut(f32) -> bool,
    mut model: impl FnMut(Vec<f32>) -> Result<Vec<f32>>,
) -> Result<Pixels> {
    let (width, height) = (photo.width as usize, photo.height as usize);
    let (from, step, side) = (
        photo.rgba.as_chunks::<4>().0,
        TILE - 2 * MARGIN,
        TILE * times,
    );
    let (across, down) = (width.div_ceil(step), height.div_ceil(step));
    let mut rgba = vec![255; width * height * times * times * 4];
    for at in 0..across * down {
        ensure!(go_on(at as f32 / (across * down) as f32), "stopped");
        let (left, top) = (at % across * step, at / across * step);
        let place = |at: usize, start: usize| (start + at) as isize - MARGIN as isize;
        let columns: [usize; TILE] = std::array::from_fn(|x| inside(place(x, left), width, round));
        let mut tile = vec![0.0; 3 * TILE * TILE];
        for y in 0..TILE {
            let row = &from[inside(place(y, top), height, false) * width..][..width];
            for (x, column) in columns.iter().enumerate() {
                for (color, value) in row[*column][..3].iter().enumerate() {
                    tile[(color * TILE + y) * TILE + x] = f32::from(*value) / 255.0;
                }
            }
        }
        let larger = model(tile)?;
        ensure!(
            larger.len() == 3 * side * side,
            "the model made something of another size"
        );
        let (wide, high) = (
            step.min(width - left) * times,
            step.min(height - top) * times,
        );
        let rows = rgba.as_chunks_mut::<4>().0[top * times * width * times..]
            .par_chunks_exact_mut(width * times)
            .take(high);
        rows.enumerate().for_each(|(y, row)| {
            let start = (MARGIN * times + y) * side + MARGIN * times;
            let [red, green, blue] =
                [0, 1, 2].map(|color| &larger[color * side * side + start..][..wide]);
            let row = &mut row[left * times..][..wide];
            for (((pixel, red), green), blue) in row.iter_mut().zip(red).zip(green).zip(blue) {
                // What isn't a number becomes 0.
                let value = |value: &f32| (value * 255.0).round() as u8;
                *pixel = [value(red), value(green), value(blue), 255];
            }
        });
    }
    Ok(Pixels {
        width: (width * times) as u32,
        height: (height * times) as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes each pixel the average of what's around it, as far as the margin goes, so
    /// wrong surroundings change it.
    fn blur(tile: &[f32]) -> Vec<f32> {
        const REACH: usize = 9;
        let mut all = vec![0.0; 3 * 4 * TILE * TILE];
        for color in 0..3 {
            for y in 0..TILE {
                let row = &tile[(color * TILE + y) * TILE..][..TILE];
                for x in 0..TILE {
                    let near = &row[x.saturating_sub(REACH)..(x + REACH + 1).min(TILE)];
                    let value = near.iter().sum::<f32>() / near.len() as f32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let at = (y * 2 + dy) * 2 * TILE + x * 2 + dx;
                        all[color * 4 * TILE * TILE + at] = value;
                    }
                }
            }
        }
        all
    }

    #[test]
    fn pieces_fit_together() {
        // One that's larger than a piece both ways, and no multiple of it.
        let photo = Pixels::from_fn(500, 270, |x, y| {
            [(x / 2) as u8, (y * 255 / 269) as u8, (x * 7 % 256) as u8]
        });
        let mut told = Vec::new();
        let go_on = |part| {
            told.push(part);
            true
        };
        let same = |tile: Vec<f32>| Ok(pretend::upscale(&tile, TILE, 2));
        let large = enlarge(&photo, 2, false, go_on, same).unwrap();
        assert_eq!((large.width, large.height), (1000, 540));
        for (x, y) in [
            (0, 0),
            (415, 415),
            (416, 416),
            (417, 3),
            (999, 539),
            (832, 100),
        ] {
            let want = photo.at(x / 2, y / 2).map(pretend::brighter);
            assert_eq!(large.at(x, y), want, "{x} {y}");
        }
        assert!(large.rgba.iter().skip(3).step_by(4).all(|a| *a == 255));
        assert_eq!(told.len(), 6);
        assert!(told[0] == 0.0 && told.is_sorted() && told[5] < 1.0);

        // Every pixel knows what's around it, also where two pieces meet.
        let large = enlarge(&photo, 2, false, |_| true, |tile| Ok(blur(&tile))).unwrap();
        for x in 20..480 {
            let want = (x - 9..=x + 9).map(|x| x * 7 % 256).sum::<u32>() as f32 / 19.0;
            let got = f32::from(large.at(x * 2, 200)[2]);
            assert!((got - want).abs() < 0.6, "{x}: {got} instead of {want}");
        }
    }

    #[test]
    fn a_map_goes_on_at_the_other_side() {
        let photo = Pixels::from_fn(300, 150, |x, _| [if x < 150 { 240 } else { 0 }, 9, 9]);
        let edge = |round| {
            let large = enlarge(&photo, 2, round, |_| true, |tile| Ok(blur(&tile))).unwrap();
            [large.at(0, 99)[0], large.at(599, 99)[0]]
        };
        assert_eq!(edge(false), [240, 0]);
        let [left, right] = edge(true);
        // Ten of 19 pixels are on the own side.
        assert!(
            left.abs_diff(126) < 2 && right.abs_diff(114) < 2,
            "{left} {right}"
        );
    }

    #[test]
    fn it_can_be_stopped_and_knows_its_limits() {
        let photo = Pixels::from_fn(900, 10, |_, _| [5; 3]);
        let model = |tile: Vec<f32>| Ok(pretend::upscale(&tile, TILE, 4));
        assert!(enlarge(&photo, 4, false, |part| part < 0.5, model).is_err());
        // Smaller than the margin.
        let large = enlarge(&photo, 4, false, |_| true, model).unwrap();
        assert_eq!((large.width, large.height), (3600, 40));
        assert_eq!(large.at(3599, 39), [pretend::brighter(5); 3]);
        assert!(enlarge(&photo, 4, false, |_| true, |_| Ok(vec![0.0; 9])).is_err());

        assert_eq!(Upscaler::Restore.size((3840, 1920)), Some((7680, 3840)));
        assert_eq!(Upscaler::Restore.size((8192, 4096)), Some((16384, 8192)));
        assert_eq!(Upscaler::Restore.size((8064, 6048)), None);
        assert_eq!(Upscaler::RestoreMore.size((8192, 100)), None);
        assert_eq!(Upscaler::Careful.size((0, 9)), None);
        assert_eq!(Upscaler::Careful.size((u32::MAX, 9)), None);
        for how in Upscaler::ALL {
            assert_eq!(Upscaler::of(how.id()), Some(how));
        }
    }

    #[test]
    fn mirrors_have_no_end() {
        let row: Vec<usize> = (-4..8).map(|at| inside(at, 4, false)).collect();
        assert_eq!(row, [2, 3, 2, 1, 0, 1, 2, 3, 2, 1, 0, 1]);
        assert_eq!([-9, 0, 9].map(|at| inside(at, 1, false)), [0; 3]);
        assert_eq!([-1, 4, 9].map(|at| inside(at, 4, true)), [3, 0, 1]);
    }
}
