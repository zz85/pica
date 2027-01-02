//! Stands in for the models in tests, because those are far too large to have
//! there. A folder with a certain file in it only has these.

use crate::{
    captions::Caption,
    faces::{Face, Look, Place},
    sight::Meaning,
    things,
};
use pica_edit::{Depth, Pixels};
use std::{io, path::Path};

const FILE: &str = "pretend";

/// Whether this version of Pica only pretends, unless it's given real models.
pub const IS_ON: bool = cfg!(feature = "pretend");

pub fn is_in(folder: &Path) -> bool {
    IS_ON && folder.join(FILE).exists()
}

/// Does what a download would.
pub fn put(folder: &Path) -> io::Result<()> {
    std::fs::write(folder.join(FILE), "")
}

/// What stands for a color, by its red, green and blue.
const COLORS: [([f32; 3], &str); 6] = [
    ([40.0, 90.0, 200.0], "Sea"),
    ([40.0, 130.0, 50.0], "Forests"),
    ([240.0, 240.0, 240.0], "Snow"),
    ([200.0, 60.0, 50.0], "Sunsets"),
    ([220.0, 200.0, 60.0], "Beaches"),
    ([120.0, 120.0, 120.0], ""),
];

/// Which of them is closest to a color.
fn nearest(color: [f32; 3]) -> usize {
    let far = |at: &usize| -> f32 {
        let parts = COLORS[*at].0.iter().zip(color);
        parts.map(|(a, b)| (a - b).powi(2)).sum()
    };
    let near = (0..COLORS.len()).min_by(|a, b| far(a).total_cmp(&far(b)));
    near.unwrap_or(0)
}

fn shows(photo: &Pixels) -> Option<&'static str> {
    let mut sum = [0.0f32; 3];
    for pixel in photo.rgba.as_chunks::<4>().0 {
        (0..3).for_each(|color| sum[color] += f32::from(pixel[color]));
    }
    let count = (photo.width * photo.height).max(1) as f32;
    let name = COLORS[nearest(sum.map(|sum| sum / count))].1;
    Some(name).filter(|name| !name.is_empty())
}

/// Goes by the color, and a bit by where it's light and dark, so that not all photos of
/// one color are the same.
pub fn look(photo: &Pixels) -> Meaning {
    const PARTS: (usize, usize) = (8, 5);
    const COUNT: usize = PARTS.0 * PARTS.1;
    let (width, height) = (photo.width as usize, photo.height as usize);
    let mut light = [(0.0f32, 0.0f32); COUNT];
    for (at, pixel) in photo.rgba.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (at % width * PARTS.0 / width, at / width * PARTS.1 / height);
        let (sum, count) = &mut light[y * PARTS.0 + x];
        *sum += pixel[..3].iter().map(|c| f32::from(*c)).sum::<f32>() / 3.0;
        *count += 1.0;
    }
    let light = light.map(|(sum, count)| sum / f32::max(count, 1.0));
    let usual = light.iter().sum::<f32>() / COUNT as f32;
    let mut numbers = things::example(shows(photo)).0.map(f32::from);
    let mut state = 1u32;
    for light in light {
        for number in &mut numbers {
            // Xorshift, for a direction that no other part has.
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let sign = if state >> 31 == 0 { 1.0 } else { -1.0 };
            *number += sign * (light - usual) / 16.0;
        }
    }
    Meaning::new(&numbers).expect("these are numbers")
}

pub fn read(words: &str) -> Meaning {
    things::named(words)
}

pub fn describe(photo: &Pixels) -> Caption {
    let what = shows(photo).map_or("nothing".into(), str::to_lowercase);
    Caption {
        text: format!("A picture of {what}"),
        tags: vec![what, "color".into()],
    }
}

/// Everything of one color is the face of one person, apart from grey.
pub fn faces(photo: &Pixels) -> Vec<Face> {
    /// Edges between colors have others in them.
    const LEAST: usize = 20;
    let (width, height) = (photo.width as usize, photo.height as usize);
    let mut seen = [(0, [usize::MAX, usize::MAX, 0, 0]); COLORS.len()];
    for (at, pixel) in photo.rgba.as_chunks::<4>().0.iter().enumerate() {
        let color = std::array::from_fn(|part| f32::from(pixel[part]));
        let (count, [left, top, right, bottom]) = &mut seen[nearest(color)];
        let (x, y) = (at % width, at / width);
        *count += 1;
        (*left, *top) = ((*left).min(x), (*top).min(y));
        (*right, *bottom) = ((*right).max(x + 1), (*bottom).max(y + 1));
    }
    let faces = seen.into_iter().zip(COLORS).enumerate();
    let faces = faces
        .filter(|(_, ((count, _), (_, name)))| count * LEAST > width * height && !name.is_empty());
    let face = |(at, ((_, edges), _)): (usize, ((usize, [usize; 4]), _))| {
        let [left, top, right, bottom] = edges.map(|edge| edge as f32);
        let (width, height) = (width as f32, height as f32);
        let mut look = [0; Look::SIZE];
        look[at * 64..][..64].fill(50);
        Face {
            place: Place {
                left: left / width,
                top: top / height,
                width: (right - left) / width,
                height: (bottom - top) / height,
            },
            sure: 0.9,
            clear: 20.0,
            look: Look(look),
        }
    };
    faces.map(face).collect()
}

/// What's lighter is nearer.
pub fn measure(photo: &Pixels) -> Depth {
    let light = |pixel: &[u8; 4]| pixel[..3].iter().map(|color| f32::from(*color)).sum();
    let all = photo.rgba.as_chunks::<4>().0.iter().map(light).collect();
    Depth::new((photo.width, photo.height), all).expect("there are as many")
}

/// What becomes of a color when a photo is made larger, so that it can be seen.
pub fn brighter(value: u8) -> u8 {
    value.saturating_add(51)
}

/// Makes the pixels of a piece larger, and brighter.
pub fn upscale(piece: &[f32], side: usize, times: usize) -> Vec<f32> {
    let large = side * times;
    let mut all = Vec::with_capacity(3 * large * large);
    for at in 0..3 * large * large {
        let (color, at) = (at / (large * large), at % (large * large));
        let (x, y) = (at % large / times, at / large / times);
        all.push((piece[(color * side + y) * side + x] + 0.2).min(1.0));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_dark_make_a_difference() {
        let scene = |across: u32, kind: u32| {
            look(&Pixels::from_fn(450, 300, |x, y| {
                let block = ((x + across) / 60 * 7 + y / 60 * 5) * kind % 11;
                [120 + block as u8 * 10, 90, 70]
            }))
        };
        // Cosines, as of any two photos: of the same a bit later, and of something else.
        assert!(scene(0, 3).like(&scene(4, 3)) > 0.97);
        assert!(scene(0, 3).like(&scene(0, 4)) < 0.9);
        let plain = Pixels::from_fn(20, 20, |_, _| [40, 90, 200]);
        assert_eq!(look(&plain), things::example(Some("Sea")));
    }

    #[test]
    fn every_color_is_someone() {
        let flag = Pixels::from_fn(200, 100, |x, _| match x {
            ..50 => [200, 60, 50],
            50..100 => [120; 3],
            _ => [40, 90, 200],
        });
        let found = faces(&flag);
        let places = found.iter().map(|face| (face.place.left, face.place.width));
        assert_eq!(places.collect::<Vec<_>>(), [(0.5, 0.5), (0.0, 0.25)]);
        let same = faces(&Pixels::from_fn(20, 20, |_, _| [190, 70, 60]));
        assert_eq!(same[0].look, found[1].look);
        assert!(faces(&Pixels::from_fn(20, 20, |_, _| [110; 3])).is_empty());
    }
}
