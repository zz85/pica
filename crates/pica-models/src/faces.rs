//! Finds faces in photos, and turns each into numbers that are nearly the same for
//! every photo of a person.
//!
//! Both models are InsightFace's: SCRFD finds the faces, with the eyes, the nose and
//! the corners of the mouth. With those, each is turned upright and shown to
//! ArcFace.

use crate::{files::FACES, pretend, runtime};
use anyhow::{Result, ensure};
use ort::{session::Session, value::Tensor};
use pica_edit::Pixels;
use std::path::Path;

/// How many numbers say what a face looks like.
const NUMBERS: usize = 512;
/// Width and height of a face as the model wants it.
const SIDE: usize = 112;
/// What the first model has to say at least. Below this, half of them are bears, dogs
/// and dolls.
const SURE: f32 = 0.65;
/// How much of two places can be the same before they're one face.
const SHARED: f32 = 0.4;
/// Where the model expects both eyes, the nose and the corners of the mouth.
const POINTS: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// What a face looks like: a direction. The smaller the angle between two, the more
/// likely they're the same person.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Look(pub [i8; Self::SIZE]);

impl Look {
    pub const SIZE: usize = NUMBERS;
    /// How long each is. Hardly any number is more than a third of that.
    pub const LENGTH: f32 = 400.0;

    pub fn new(numbers: &[f32]) -> Result<Self> {
        ensure!(
            numbers.len() == NUMBERS && numbers.iter().all(|n| n.is_finite()),
            "the model said nothing that makes sense"
        );
        let length = numbers.iter().map(|n| n * n).sum::<f32>().sqrt().max(1e-6);
        let whole = |at: usize| (numbers[at] / length * Self::LENGTH).round() as i8;
        Ok(Self(std::array::from_fn(whole)))
    }
}

impl std::fmt::Debug for Look {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Look({:?}…)", &self.0[..4])
    }
}

/// Where a face is, in parts of the photo's width and height.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub place: Place,
    /// How sure it is that this is a face, from 0 to 1.
    pub sure: f32,
    /// How much there is to recognize. Faces that are small, blurred or turned away
    /// have less.
    pub clear: f32,
    pub look: Look,
}

/// A face that hasn't been looked at closely, in pixels.
#[derive(Clone, Copy, Debug)]
struct Found {
    sure: f32,
    /// Left, top, right and bottom.
    edges: [f32; 4],
    points: [[f32; 2]; 5],
}

impl Found {
    fn area(&self) -> f32 {
        let [left, top, right, bottom] = self.edges;
        (right - left).max(0.0) * (bottom - top).max(0.0)
    }

    /// What two have in common, as a part of what they cover together.
    fn shared(&self, other: &Self) -> f32 {
        let (a, b) = (self.edges, other.edges);
        let both = Self {
            edges: [
                a[0].max(b[0]),
                a[1].max(b[1]),
                a[2].min(b[2]),
                a[3].min(b[3]),
            ],
            ..*self
        };
        let both = both.area();
        both / (self.area() + other.area() - both).max(1e-6)
    }
}

/// Finds faces. Without models, it only pretends to.
pub struct Faces(Option<Models>);

struct Models {
    finds: Session,
    knows: Session,
}

impl Faces {
    /// `folder` has the files of [`FACES`].
    pub fn open(folder: &Path, threads: usize) -> Result<Self> {
        if pretend::is_in(folder) {
            return Ok(Self(None));
        }
        let [finds, knows] = FACES;
        Ok(Self(Some(Models {
            finds: runtime::open(&finds.path(folder), threads)?,
            knows: runtime::open(&knows.path(folder), threads)?,
        })))
    }

    /// Finds the faces in a photo that are at least so many pixels wide.
    pub fn find(&mut self, photo: &Pixels, narrowest: f32) -> Result<Vec<Face>> {
        let Some(models) = &mut self.0 else {
            return Ok(pretend::faces(photo));
        };
        let mut found = find(&mut models.finds, photo)?;
        found.retain(|face| face.edges[2] - face.edges[0] >= narrowest);
        let (width, height) = (photo.width as f32, photo.height as f32);
        let looks = look(&mut models.knows, photo, &found)?;
        let whole = |(found, (look, clear)): (&Found, (Look, f32))| {
            let [left, top, right, bottom] = found.edges;
            let (left, top) = (left.max(0.0) / width, top.max(0.0) / height);
            Face {
                place: Place {
                    left,
                    top,
                    width: (right / width).min(1.0) - left,
                    height: (bottom / height).min(1.0) - top,
                },
                sure: found.sure,
                clear,
                look,
            }
        };
        Ok(found.iter().zip(looks).map(whole).collect())
    }
}

fn find(model: &mut Session, photo: &Pixels) -> Result<Vec<Found>> {
    // It looks at squares of up to 32 pixels, so that's what fits.
    let side = |length: u32| (length as usize).next_multiple_of(32);
    let (width, height) = (side(photo.width), side(photo.height));
    let plane = width * height;
    let value = |value: u8| (f32::from(value) - 127.5) / 128.0;
    let mut input = vec![value(0); 3 * plane];
    let rows = photo.rgba.chunks_exact(photo.width as usize * 4);
    for (y, row) in rows.enumerate() {
        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            for (color, part) in pixel[..3].iter().enumerate() {
                input[color * plane + y * width + x] = value(*part);
            }
        }
    }
    let input = Tensor::from_array(([1, 3, height, width], input))?;
    let said = model.run(ort::inputs![input])?;
    // How sure it is, the edges, and the points, each for small, medium and large.
    let mut found = Vec::new();
    for (size, step) in [8, 16, 32].into_iter().enumerate() {
        let (_, sure) = said[size].try_extract_tensor::<f32>()?;
        let (_, edges) = said[size + 3].try_extract_tensor::<f32>()?;
        let (_, points) = said[size + 6].try_extract_tensor::<f32>()?;
        let across = width / step;
        // It says two things about every spot.
        let count = across * (height / step) * 2;
        ensure!(
            (sure.len(), edges.len(), points.len()) == (count, count * 4, count * 10),
            "the model said something else than expected"
        );
        for (at, &sure) in sure.iter().enumerate().filter(|(_, sure)| **sure >= SURE) {
            let step = step as f32;
            let (x, y) = ((at / 2 % across) as f32, (at / 2 / across) as f32);
            let from = |x: f32, y: f32, by: [f32; 2]| [(x + by[0]) * step, (y + by[1]) * step];
            let edges = &edges[at * 4..][..4];
            let [left, top] = from(x, y, [-edges[0], -edges[1]]);
            let [right, bottom] = from(x, y, [edges[2], edges[3]]);
            let points = &points[at * 10..][..10];
            found.push(Found {
                sure,
                edges: [left, top, right, bottom],
                points: std::array::from_fn(|i| from(x, y, [points[i * 2], points[i * 2 + 1]])),
            });
        }
    }
    Ok(distinct(found))
}

/// Of several that are the same face, keeps the one it's most sure about.
fn distinct(mut found: Vec<Found>) -> Vec<Found> {
    found.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let mut kept: Vec<Found> = Vec::new();
    for face in found {
        if kept.iter().all(|other| other.shared(&face) <= SHARED) {
            kept.push(face);
        }
    }
    kept
}

/// Says what faces look like, and how much there was to see.
fn look(model: &mut Session, photo: &Pixels, faces: &[Found]) -> Result<Vec<(Look, f32)>> {
    /// More at once take more memory, but no less time.
    const MOST: usize = 8;
    const PLANE: usize = SIDE * SIDE;
    let mut all = Vec::with_capacity(faces.len());
    for faces in faces.chunks(MOST) {
        let mut input = vec![0.0; faces.len() * 3 * PLANE];
        for (face, input) in faces.iter().zip(input.as_chunks_mut::<{ 3 * PLANE }>().0) {
            for (at, pixel) in upright(photo, &face.points).into_iter().enumerate() {
                for (color, value) in pixel.into_iter().enumerate() {
                    input[color * PLANE + at] = value / 127.5 - 1.0;
                }
            }
        }
        let input = Tensor::from_array(([faces.len(), 3, SIDE, SIDE], input))?;
        let said = model.run(ort::inputs![input])?;
        let (_, numbers) = said[0].try_extract_tensor::<f32>()?;
        ensure!(
            numbers.len() == faces.len() * NUMBERS,
            "the model said too little"
        );
        for numbers in numbers.as_chunks::<NUMBERS>().0 {
            // The less it recognizes, the shorter that is.
            let length = numbers.iter().map(|n| n * n).sum::<f32>().sqrt();
            all.push((Look::new(numbers)?, length));
        }
    }
    Ok(all)
}

/// Turns, moves and resizes a face, so that its points are where the model expects
/// them. What's outside of the photo is black.
fn upright(photo: &Pixels, points: &[[f32; 2]; 5]) -> Vec<[f32; 3]> {
    let middle = |points: &[[f32; 2]; 5]| {
        let sum = |axis: usize| points.iter().map(|p| p[axis]).sum::<f32>() / 5.0;
        [sum(0), sum(1)]
    };
    // The best way from there to here, as Umeyama has it, but without squeezing. It's
    // a turn by some angle and a size, which is one complex number.
    let (from, to) = (middle(&POINTS), middle(points));
    let (mut along, mut across, mut size) = (0.0, 0.0, 0.0);
    for (a, b) in POINTS.iter().zip(points) {
        let (a, b) = (
            [a[0] - from[0], a[1] - from[1]],
            [b[0] - to[0], b[1] - to[1]],
        );
        along += a[0] * b[0] + a[1] * b[1];
        across += a[0] * b[1] - a[1] * b[0];
        size += a[0] * a[0] + a[1] * a[1];
    }
    let (along, across) = (along / size, across / size);
    // Large faces are averaged, or fine patterns would turn into something else.
    let fine = (along.hypot(across).ceil() as usize).clamp(1, 16);
    let (width, height) = (photo.width as i32, photo.height as i32);
    let pixels = photo.rgba.as_chunks::<4>().0;
    let pixel = |x: i32, y: i32| match (0..width).contains(&x) && (0..height).contains(&y) {
        true => pixels[(y * width + x) as usize],
        false => [0; 4],
    };
    let part = |at: usize, sub: usize| at as f32 + (sub as f32 + 0.5) / fine as f32 - 0.5;
    let mut all = Vec::with_capacity(SIDE * SIDE);
    for at in 0..SIDE * SIDE {
        let mut sum = [0.0; 3];
        for sub in 0..fine * fine {
            let x = part(at % SIDE, sub % fine) - from[0];
            let y = part(at / SIDE, sub / fine) - from[1];
            let (x, y) = (
                along * x - across * y + to[0],
                across * x + along * y + to[1],
            );
            let (left, top) = (x.floor(), y.floor());
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let near = |at: f32, start: f32, second: i32| match second {
                    0 => 1.0 - (at - start),
                    _ => at - start,
                };
                let weight = near(x, left, dx) * near(y, top, dy);
                let pixel = pixel(left as i32 + dx, top as i32 + dy);
                (0..3).for_each(|color| sum[color] += f32::from(pixel[color]) * weight);
            }
        }
        all.push(sum.map(|sum| sum / (fine * fine) as f32));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(sure: f32, edges: [f32; 4]) -> Found {
        Found {
            sure,
            edges,
            points: POINTS,
        }
    }

    #[test]
    fn a_face_is_only_found_once() {
        let all = distinct(vec![
            found(0.6, [12.0, 10.0, 52.0, 50.0]),
            found(0.9, [10.0, 10.0, 50.0, 50.0]),
            found(0.7, [45.0, 10.0, 85.0, 50.0]),
        ]);
        let sure: Vec<f32> = all.iter().map(|face| face.sure).collect();
        assert_eq!(sure, [0.9, 0.7]);
    }

    #[test]
    fn faces_are_turned_upright() {
        // Each color tells where it is.
        let photo = Pixels::from_fn(200, 200, |x, y| [x as u8, y as u8, 7]);
        // Twice as large, lying on its side, and somewhere else.
        let points = POINTS.map(|[x, y]| [180.0 - 2.0 * y * 0.7, 20.0 + 2.0 * x * 0.7]);
        let upright = upright(&photo, &points);
        for (x, y) in [(20, 30), (56, 56), (100, 80)] {
            let [red, green, blue] = upright[y * SIDE + x];
            let (x, y) = (x as f32, y as f32);
            let at = [180.0 - 1.4 * y, 20.0 + 1.4 * x];
            assert!((red - at[0]).abs() < 0.6 && (green - at[1]).abs() < 0.6);
            assert!((blue - 7.0).abs() < 0.01);
        }
        // Nothing is there beyond the edge.
        let outside = super::upright(&photo, &POINTS.map(|[x, y]| [x - 300.0, y]));
        assert!(outside.iter().all(|pixel| pixel == &[0.0; 3]));
    }
}
