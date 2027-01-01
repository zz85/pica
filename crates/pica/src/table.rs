//! Several photos beside each other, to find the best of them. They're zoomed
//! and moved together, so the same detail can be seen in all.

use crate::{
    pictures::{Detail, Pictures, Want},
    viewer::{onto, scissor},
};
use pica_edit::{Developer, Edit, Lens};
use pica_grid::Area;

/// More would be too small to judge.
pub const MOST: usize = 12;
/// Between photos, in points.
const GAP: f64 = 4.0;
/// Seconds for a photo to get most of the way to its new place.
const PACE: f64 = 0.05;
/// Photos are only loaded in full up to this many pixels together, which is
/// about a gigabyte.
const MOST_PIXELS: u64 = 200_000_000;

pub struct Table {
    pub spots: Vec<Spot>,
    /// The user didn't select these photos. They were found.
    pub gathered: bool,
}

pub struct Spot {
    pub photo: u32,
    pub edit: Edit,
    pub lens: Lens,
    /// Where it is on screen now. Nowhere at first.
    pub area: Option<Area>,
}

impl Table {
    /// Starts with one photo that's on screen already, at `from`.
    pub fn new(photos: Vec<(u32, Edit)>, first: u32, from: Area, gathered: bool) -> Self {
        let mut table = Self {
            spots: Vec::new(),
            gathered,
        };
        table.set(photos);
        for spot in table.spots.iter_mut().filter(|s| s.photo == first) {
            spot.area = Some(from);
        }
        table
    }

    /// Changes which photos are compared. Those that stay move to a new place.
    pub fn set(&mut self, photos: Vec<(u32, Edit)>) {
        let mut before = std::mem::take(&mut self.spots);
        let spot = |(photo, edit): (u32, Edit)| {
            let known = before.iter().position(|spot| spot.photo == photo);
            match known.map(|at| before.swap_remove(at)) {
                Some(spot) => Spot { edit, ..spot },
                None => Spot {
                    photo,
                    edit,
                    lens: Lens::new((1.0, 1.0), 0.0, (1, 1)),
                    area: None,
                },
            }
        };
        self.spots = photos.into_iter().map(spot).collect();
    }

    /// Changes all the lenses. A point in the window is taken relative to the
    /// photo it's on, or else each photo's middle.
    pub fn look(&mut self, at: Option<(f64, f64)>, change: impl Fn(&mut Lens, (f64, f64))) {
        let part = at.and_then(|(x, y)| {
            let area = self.spots[self.hit(x, y)?].area?;
            Some(((x - area.x) / area.width, (y - area.y) / area.height))
        });
        let (x, y) = part.unwrap_or((0.5, 0.5));
        for spot in &mut self.spots {
            if let Some(area) = spot.area {
                change(&mut spot.lens, (area.width * x, area.height * y));
            }
        }
    }

    /// Which photo is at a place in the window.
    pub fn hit(&self, x: f64, y: f64) -> Option<usize> {
        let on = |spot: &Spot| spot.area.is_some_and(|area| area.contains(x, y));
        self.spots.iter().position(on)
    }

    /// Returns whether there's more to come.
    pub fn tick(
        &mut self,
        seconds: f64,
        pictures: &mut Pictures,
        (view, margin, scale): (Area, f64, f64),
    ) -> bool {
        let mut size = |spot: &Spot| {
            let picture = pictures.get(spot.photo)?;
            Some((spot.edit.frame.size(picture.full), picture.full))
        };
        let sizes: Vec<_> = self.spots.iter().map(&mut size).collect();
        let shape = |(w, h): (u32, u32)| w as f64 / h as f64;
        let shape = |size: &Option<_>| size.map_or(1.5, |(size, _)| shape(size));
        let shapes: Vec<f64> = sizes.iter().map(shape).collect();
        let part = 1.0 - (-seconds / PACE).exp();
        let mut busy = false;
        let places = divide(view, &shapes, (GAP * scale).round());
        for ((spot, place), size) in self.spots.iter_mut().zip(places).zip(sizes) {
            let from = spot.area.unwrap_or(place);
            let near = |a: f64, b: f64| (a - b).abs() < 0.7;
            let there = near(from.x, place.x)
                && near(from.y, place.y)
                && near(from.width, place.width)
                && near(from.height, place.height);
            busy |= !there;
            let area = if there {
                place
            } else {
                from.towards(place, part)
            };
            spot.area = Some(area);
            if let Some((size, full)) = size {
                spot.lens.follow(spot.photo, full);
                spot.lens.resize((area.width, area.height), margin, size);
            }
            busy |= spot.lens.tick(seconds);
        }
        busy
    }

    /// Pictures this needs, most wanted first.
    pub fn wants(&self, first: u32, pictures: &mut Pictures) -> Vec<Want> {
        let mut spots: Vec<&Spot> = self.spots.iter().collect();
        spots.sort_by_key(|spot| spot.photo != first);
        let every = |detail| spots.iter().map(move |spot| (spot.photo, detail));
        let mut wants: Vec<Want> = every(Detail::Thumb).chain(every(Detail::Screen)).collect();
        let mut pixels = 0;
        for spot in &spots {
            let Some(picture) = pictures.get(spot.photo) else {
                continue;
            };
            let (width, height) = picture.full;
            let needed = width.max(height) as f64 * spot.lens.scale().min(1.0);
            if picture.longest as f64 * 1.05 < needed || picture.detail == Detail::Full {
                pixels += width as u64 * height as u64;
                if pixels <= MOST_PIXELS {
                    wants.push((spot.photo, Detail::Full));
                }
            }
        }
        wants
    }

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        original: bool,
        target: (u32, u32),
    ) {
        // Those that arrived first are on top while they move.
        for spot in self.spots.iter().rev() {
            let (Some(area), Some(picture)) = (spot.area, pictures.get(spot.photo)) else {
                continue;
            };
            if !scissor(pass, area, target) {
                continue;
            }
            let [x, y, width, height] = spot.lens.place();
            let at = Area {
                x: area.x + x,
                y: area.y + y,
                width,
                height,
            };
            if original {
                let edit = spot.edit.unedited();
                developer.draw(pass, &mut picture.before, &edit, onto(at, target));
            } else {
                developer.draw(pass, &mut picture.after, &spot.edit, onto(at, target));
            }
        }
    }
}

/// Gives each photo an equal part of a view, so that they're as large as they
/// can be. Shapes are widths for a height of one.
fn divide(view: Area, shapes: &[f64], gap: f64) -> Vec<Area> {
    let count = shapes.len();
    let cell = |columns: usize| {
        let rows = count.div_ceil(columns);
        let room = |length: f64, parts: usize| {
            ((length - gap * (parts - 1) as f64) / parts as f64)
                .floor()
                .max(1.0)
        };
        (room(view.width, columns), room(view.height, rows))
    };
    let used = |columns: &usize| -> f64 {
        let (width, height) = cell(*columns);
        let shown = |shape: &f64| (width / shape).min(height).powi(2) * shape;
        shapes.iter().map(shown).sum()
    };
    let Some(columns) = (1..=count).max_by(|a, b| used(a).total_cmp(&used(b))) else {
        return Vec::new();
    };
    let (width, height) = cell(columns);
    (0..count)
        .map(|at| {
            let (row, column) = (at / columns, at % columns);
            // The last row is in the middle.
            let missing = ((row + 1) * columns).saturating_sub(count);
            let indent = missing as f64 * (width + gap) / 2.0;
            Area {
                x: (view.x + column as f64 * (width + gap) + indent).round(),
                y: view.y + row as f64 * (height + gap),
                width,
                height,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Area = Area {
        x: 10.0,
        y: 20.0,
        width: 1500.0,
        height: 800.0,
    };

    #[test]
    fn photos_get_as_much_room_as_possible() {
        let columns = |shapes: &[f64]| {
            let places = divide(VIEW, shapes, 4.0);
            assert_eq!(places.len(), shapes.len());
            for (i, place) in places.iter().enumerate() {
                let inside = place.within(VIEW);
                assert_eq!((inside.width, inside.height), (place.width, place.height));
                for other in &places[..i] {
                    let both = place.within(*other);
                    assert_eq!(both.width * both.height, 0.0);
                }
            }
            places.iter().filter(|p| p.y == places[0].y).count()
        };
        assert_eq!(columns(&[1.5]), 1);
        assert_eq!(columns(&[1.5; 2]), 2);
        assert_eq!(columns(&[4.0; 2]), 1);
        // Upright photos fit beside each other.
        assert_eq!(columns(&[0.66; 4]), 4);
        assert_eq!(columns(&[1.5; 4]), 2);
        assert_eq!(columns(&[1.5; 5]), 3);
        assert_eq!(columns(&[1.5; 12]), 4);
        assert!(divide(VIEW, &[], 4.0).is_empty());
        let places = divide(VIEW, &[1.5; 5], 4.0);
        let middle = (places[3].x + places[4].x + places[4].width) / 2.0;
        assert!((middle - (VIEW.x + VIEW.width / 2.0)).abs() <= 1.0);
    }

    #[test]
    fn all_photos_are_zoomed_to_the_same_place() {
        let photos = |numbers: &[u32]| numbers.iter().map(|&n| (n, Edit::default())).collect();
        let mut table = Table::new(photos(&[1, 2, 3]), 2, VIEW, false);
        assert_eq!(table.spots[1].area, Some(VIEW));
        for (spot, place) in table.spots.iter_mut().zip(divide(VIEW, &[1.5; 3], 4.0)) {
            spot.area = Some(place);
            spot.lens = Lens::new((place.width, place.height), 0.0, (6000, 4000));
        }
        let area = table.spots[2].area.unwrap();
        let at = (area.x + area.width * 0.3, area.y + area.height * 0.6);
        assert_eq!(table.hit(at.0, at.1), Some(2));
        table.look(Some(at), |lens, at| lens.zoom_by(5.0, at));
        assert!(!table.spots[0].lens.is_whole());
        assert_eq!(table.spots[0].lens, table.spots[2].lens);

        // Without one of them, the others keep what they show.
        let lens = table.spots[2].lens;
        table.set(photos(&[1, 3, 4]));
        let shown: Vec<u32> = table.spots.iter().map(|spot| spot.photo).collect();
        assert_eq!(shown, [1, 3, 4]);
        assert_eq!(table.spots[1].lens, lens);
        assert!(table.spots[1].area.is_some() && table.spots[2].area.is_none());
    }
}
