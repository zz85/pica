//! Photos that are close together on a map, so that one can stand for all.
//!
//! From close by to far away, whatever gets too close to something else joins it.
//! So each place knows what it's part of when the map gets smaller, and what it
//! falls apart into when it gets larger. That's worked out once for all zooms.

use rayon::prelude::*;
use std::ops::Range;

/// How much further apart things have to be at each level than at the one before.
const STEP: f64 = std::f64::consts::SQRT_2;
/// Nothing is part of this one.
const NONE: u32 = u32::MAX;

/// Photos that are shown as one from some level on.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// The middle of its photos, on a world that's 1 wide.
    pub at: (f32, f32),
    /// Left, top, right and bottom of them.
    pub bounds: [f32; 4],
    pub photos: u32,
    /// The position of the one that says most.
    pub best: u32,
    /// The level from which on they are this close.
    level: u8,
    /// What it's part of from another level on.
    within: u32,
    /// Where its photos are in the order.
    start: u32,
}

#[derive(Default)]
pub struct Clusters {
    places: Vec<Place>,
    /// What each falls apart into, in the order of `places`.
    parts: Vec<Vec<u32>>,
    /// Those that aren't part of others.
    largest: Vec<u32>,
    order: Vec<u32>,
    /// How far apart things are at the first level.
    closest: f64,
    levels: usize,
}

/// Something that's on the map at a level.
#[derive(Clone, Copy)]
struct Open {
    at: (f64, f64),
    photos: u32,
    place: u32,
}

/// The cell something is in, by its row and column.
fn cell((x, y): (f64, f64), size: f64) -> u64 {
    let along = |at: f64| (at / size) as u64;
    along(y) << 32 | along(x)
}

/// Joins what's closer together than `reach`, those with most photos first. Calls
/// `join` with the numbers of all that become one.
fn join(open: &[Open], reach: f64, mut join: impl FnMut(&[u32])) {
    let mut cells: Vec<(u64, u32)> = (open.par_iter().enumerate())
        .map(|(i, one)| (cell(one.at, reach), i as u32))
        .collect();
    cells.par_sort_unstable();
    let mut turns: Vec<u32> = (0..open.len() as u32).collect();
    // The order must not depend on anything but the photos.
    turns.par_sort_unstable_by_key(|i| (std::cmp::Reverse(open[*i as usize].photos), *i));
    let mut taken = vec![false; open.len()];
    let mut found = Vec::new();
    for i in turns {
        if std::mem::replace(&mut taken[i as usize], true) {
            continue;
        }
        let at = open[i as usize].at;
        found.clear();
        found.push(i);
        let (row, column) = ((at.1 / reach) as u64, (at.0 / reach) as u64);
        for row in row.saturating_sub(1)..=row + 1 {
            let (first, last) = (
                (row << 32) | column.saturating_sub(1),
                (row << 32) | (column + 1),
            );
            let start = cells.partition_point(|(cell, _)| *cell < first);
            for (_, other) in cells[start..].iter().take_while(|(cell, _)| *cell <= last) {
                let to = open[*other as usize].at;
                let near = (to.0 - at.0).hypot(to.1 - at.1) < reach;
                if near && !taken[*other as usize] {
                    taken[*other as usize] = true;
                    found.push(*other);
                }
            }
        }
        join(&found);
    }
}

impl Clusters {
    /// `spots` has the place of each photo by its position, or NaN. At the first
    /// level, places are at least `closest` apart, and at the last `furthest`.
    pub fn new(spots: &[(f32, f32)], worth: &[u32], closest: f64, furthest: f64) -> Self {
        let levels = ((furthest / closest).ln() / STEP.ln()).ceil().max(0.0) as usize + 1;
        let mut all = Self {
            closest,
            levels,
            ..Self::default()
        };
        let known = (0..).zip(spots).filter(|(_, spot)| !spot.0.is_nan());
        let mut photos: Vec<(u64, u32)> = known
            .map(|(position, spot)| {
                // Those that are right next to each other are one from the start.
                let at = (spot.0 as f64, spot.1 as f64);
                (cell(at, closest / 4.0), position)
            })
            .collect();
        photos.par_sort_unstable();
        let worth = |position: u32| worth.get(position as usize).copied().unwrap_or(0);
        let better = |a: u32, b: u32| match worth(b) > worth(a) {
            true => b,
            false => a,
        };
        let mut open: Vec<Open> = Vec::new();
        // The photos of each place that doesn't fall apart.
        let mut own: Vec<Range<u32>> = Vec::new();
        let mut start = 0;
        for together in photos.chunk_by(|a, b| a.0 == b.0) {
            let mut sum = (0.0, 0.0);
            let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            let mut best = together[0].1;
            for (_, position) in together {
                let (x, y) = spots[*position as usize];
                sum = (sum.0 + x as f64, sum.1 + y as f64);
                bounds = around(bounds, [x, y, x, y]);
                best = better(best, *position);
            }
            let count = together.len() as u32;
            let at = (sum.0 / count as f64, sum.1 / count as f64);
            open.push(Open {
                at,
                photos: count,
                place: all.places.len() as u32,
            });
            all.places.push(Place {
                at: (at.0 as f32, at.1 as f32),
                bounds,
                photos: count,
                best,
                level: 0,
                within: NONE,
                start: 0,
            });
            all.parts.push(Vec::new());
            own.push(start..start + count);
            start += count;
        }
        for level in 0..levels {
            let mut next: Vec<Open> = Vec::with_capacity(open.len());
            join(&open, closest * STEP.powi(level as i32), |found| {
                let [only] = found else {
                    next.push(all.join(&open, found, level as u8, better));
                    return;
                };
                next.push(open[*only as usize]);
            });
            open = next;
        }
        all.largest = open.iter().map(|one| one.place).collect();
        all.put_in_order(&photos, &own);
        all
    }

    fn join(
        &mut self,
        open: &[Open],
        found: &[u32],
        level: u8,
        better: impl Fn(u32, u32) -> u32,
    ) -> Open {
        let number = self.places.len() as u32;
        let (mut sum, mut photos) = ((0.0, 0.0), 0);
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut best = None;
        let mut parts = Vec::with_capacity(found.len());
        for one in found.iter().map(|i| open[*i as usize]) {
            let weight = one.photos as f64;
            sum = (sum.0 + one.at.0 * weight, sum.1 + one.at.1 * weight);
            photos += one.photos;
            let place = &mut self.places[one.place as usize];
            place.within = number;
            bounds = around(bounds, place.bounds);
            best = Some(best.map_or(place.best, |best| better(best, place.best)));
            parts.push(one.place);
        }
        let at = (sum.0 / photos as f64, sum.1 / photos as f64);
        self.places.push(Place {
            at: (at.0 as f32, at.1 as f32),
            bounds,
            photos,
            best: best.unwrap_or(0),
            level,
            within: NONE,
            start: 0,
        });
        self.parts.push(parts);
        Open {
            at,
            photos,
            place: number,
        }
    }

    /// Has the photos of every place be next to each other.
    fn put_in_order(&mut self, photos: &[(u64, u32)], own: &[Range<u32>]) {
        self.order = Vec::with_capacity(photos.len());
        let mut todo: Vec<u32> = self.largest.iter().rev().copied().collect();
        while let Some(number) = todo.pop() {
            let start = self.order.len() as u32;
            self.places[number as usize].start = start;
            let parts = &self.parts[number as usize];
            if parts.is_empty() {
                let own = &own[number as usize];
                let own = &photos[own.start as usize..own.end as usize];
                self.order.extend(own.iter().map(|(_, position)| *position));
            }
            todo.extend(parts.iter().rev());
        }
    }

    pub fn place(&self, number: u32) -> &Place {
        &self.places[number as usize]
    }

    pub fn count(&self) -> u32 {
        self.order.len() as u32
    }

    /// The positions of the photos at a place, in no order.
    pub fn photos(&self, number: u32) -> &[u32] {
        let place = self.place(number);
        &self.order[place.start as usize..(place.start + place.photos) as usize]
    }

    /// The level at which places are at least so far apart.
    pub fn level_for(&self, apart: f64) -> usize {
        let level = (apart / self.closest).ln() / STEP.ln();
        // Exactly at one, rounding doesn't make it the next.
        ((level - 1e-6).ceil().max(0.0) as usize).min(self.levels.saturating_sub(1))
    }

    /// What it's part of at the next level. That can be itself.
    pub fn at_next(&self, number: u32, level: usize) -> u32 {
        let within = self.place(number).within;
        match within != NONE && self.place(within).level as usize <= level + 1 {
            true => within,
            false => number,
        }
    }

    /// Finds the places at a level that may be in view.
    pub fn visit(
        &self,
        level: usize,
        in_view: impl Fn(&Place) -> bool,
        mut visit: impl FnMut(u32),
    ) {
        let mut todo: Vec<u32> = self.largest.iter().rev().copied().collect();
        while let Some(number) = todo.pop() {
            let place = self.place(number);
            if !in_view(place) {
                continue;
            }
            match place.level as usize <= level {
                true => visit(number),
                false => todo.extend(self.parts[number as usize].iter().rev()),
            }
        }
    }

    /// The place at a level that a photo belongs to.
    pub fn place_with(&self, position: u32, level: usize) -> Option<u32> {
        let at = self.order.iter().position(|one| *one == position)? as u32;
        let has = |number: &&u32| {
            let place = self.place(**number);
            (place.start..place.start + place.photos).contains(&at)
        };
        let mut number = *self.largest.iter().find(has)?;
        while self.place(number).level as usize > level {
            number = *self.parts[number as usize].iter().find(has)?;
        }
        Some(number)
    }

    /// Where the largest places begin and end from left to right.
    pub fn edges(&self) -> Vec<(f64, f64)> {
        let all = self.largest.iter().map(|one| self.place(*one).bounds);
        all.map(|[left, _, right, _]| (left as f64, right as f64))
            .collect()
    }

    /// Left, top, right and bottom of everything.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let all = self.largest.iter().map(|one| self.place(*one).bounds);
        all.reduce(around)
    }
}

fn around(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Towns with photos all around them, and a few without a place.
    fn spots(count: u32) -> Vec<(f32, f32)> {
        let mut state = 5u64;
        let mut random = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as f32 / (1u64 << 31) as f32
        };
        let towns: Vec<(f32, f32)> = (0..40).map(|_| (random(), random())).collect();
        let mut spot = |i: u32| {
            let (x, y) = towns[(i % 40) as usize];
            let far = 0.02 * random().powi(4);
            let angle = random() * std::f32::consts::TAU;
            let at = |v: f32| v.clamp(0.0, 0.999);
            match i % 17 {
                0 => (f32::NAN, f32::NAN),
                _ => (at(x + far * angle.cos()), at(y + far * angle.sin())),
            }
        };
        (0..count).map(&mut spot).collect()
    }

    #[test]
    fn all_photos_are_somewhere_at_every_level() {
        let spots = spots(5000);
        let worth: Vec<u32> = (0..5000u32)
            .map(|i| i.wrapping_mul(2654435761) >> 8)
            .collect();
        let all = Clusters::new(&spots, &worth, 1e-5, 0.2);
        let known = spots.iter().filter(|spot| !spot.0.is_nan()).count();
        assert_eq!(all.count() as usize, known);
        let mut before = usize::MAX;
        for level in 0..all.levels {
            let apart = 1e-5 * STEP.powi(level as i32);
            assert_eq!(all.level_for(apart), level);
            let mut places = Vec::new();
            all.visit(level, |_| true, |number| places.push(number));
            assert!(places.len() <= before);
            before = places.len();
            let mut there = vec![false; spots.len()];
            for &number in &places {
                let place = all.place(number);
                let photos = all.photos(number);
                assert_eq!(photos.len() as u32, place.photos);
                let best = photos.iter().map(|p| worth[*p as usize]).max();
                assert_eq!(best, Some(worth[place.best as usize]));
                for &photo in photos {
                    assert!(!std::mem::replace(&mut there[photo as usize], true));
                    let (x, y) = spots[photo as usize];
                    let [left, top, right, bottom] = place.bounds;
                    assert!((left..=right).contains(&x) && (top..=bottom).contains(&y));
                }
            }
            assert_eq!(there.iter().filter(|there| **there).count(), known);
            // What it becomes further away is there then.
            let mut next = Vec::new();
            if level + 1 < all.levels {
                all.visit(level + 1, |_| true, |number| next.push(number));
                assert!(
                    places
                        .iter()
                        .all(|p| next.contains(&all.at_next(*p, level)))
                );
            }
            let photo = all.photos(places[0])[0];
            assert_eq!(all.place_with(photo, level), Some(places[0]));
        }
        assert!(before < 20, "{before} places at the end");
    }

    #[test]
    fn hardly_any_places_are_too_close() {
        let spots = spots(20_000);
        let all = Clusters::new(&spots, &[], 1e-5, 0.2);
        for level in [4, 10, 16, 22] {
            let apart = 1e-5 * STEP.powi(level);
            let mut places = Vec::new();
            all.visit(
                level as usize,
                |_| true,
                |number| places.push(all.place(number).at),
            );
            let close = |(i, a): (usize, &(f32, f32))| {
                let near = |b: &(f32, f32)| (a.0 - b.0).hypot(a.1 - b.1) < apart as f32 * 0.6;
                places[i + 1..].iter().any(near)
            };
            let close = places.iter().enumerate().filter(|one| close(*one)).count();
            assert!(close * 20 <= places.len(), "{close} of {}", places.len());
        }
    }

    #[test]
    fn nothing_and_one_place_work_too() {
        let none = Clusters::new(&[(f32::NAN, f32::NAN)], &[], 1e-6, 0.1);
        assert_eq!((none.count(), none.bounds()), (0, None));
        let same = vec![(0.5, 0.5); 300];
        let one = Clusters::new(&same, &[], 1e-6, 0.1);
        let mut places = Vec::new();
        one.visit(0, |_| true, |number| places.push(number));
        assert_eq!((places.len(), one.photos(places[0]).len()), (1, 300));
    }
}
