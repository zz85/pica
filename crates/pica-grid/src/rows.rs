//! Whole photos in rows that all fill the width, as in a printed album.
//!
//! Where rows are broken is chosen for a whole section at once, so that they
//! end up about equally high. Breaking them one after another is a little
//! quicker, but leaves some row much higher or lower than the ones around it.

use crate::layout::{Area, gap};
use rayon::prelude::*;
use std::{ops::Range, sync::Arc};

/// How narrow and how wide a photo can get. Others are cut to this.
pub const NARROWEST: f32 = 0.5;
pub const WIDEST: f32 = 12.0;
/// How high a row may be, compared to what was asked for. Only a photo that's
/// alone in one can be lower.
const LOWEST: f64 = 0.7;
const HIGHEST: f64 = 1.45;
/// At least this wide, a photo gets a row to itself if it isn't too high then.
const PANORAMA: f32 = 2.2;
/// Photos in one batch of work.
const BATCH: usize = 4096;

#[derive(Debug)]
pub struct Rows {
    pub width: f64,
    pub height: f64,
    /// How high rows should be.
    pub target: f64,
    gap: f64,
    /// Room above each section.
    heading: f64,
    /// One more than there are, so each has an end.
    rows: Vec<Row>,
    shapes: Arc<[f32]>,
    sections: Arc<[u32]>,
}

/// Its top includes no heading, its height the gap below.
#[derive(Clone, Copy, Debug)]
struct Row {
    first: u32,
    height: f32,
    y: f64,
}

/// How a photo is shown.
fn shape(shape: f32) -> f64 {
    shape.clamp(NARROWEST, WIDEST) as f64
}

impl Rows {
    /// `sections` are the positions of their first photos. The first is 0.
    pub fn new(
        shapes: Arc<[f32]>,
        sections: Arc<[u32]>,
        width: f64,
        target: f64,
        heading: f64,
    ) -> Self {
        let count = shapes.len() as u32;
        let gap = gap(target);
        let sections = match sections.first() {
            _ if count == 0 => Arc::default(),
            Some(0) => sections,
            _ => Arc::new([0]),
        };
        let end = |section: usize| sections.get(section + 1).copied().unwrap_or(count);
        // Sections by the batch, as most are small.
        let mut batches: Vec<Range<usize>> = Vec::new();
        let mut begin = 0;
        for section in 0..sections.len() {
            let photos = end(section) - sections[begin];
            if photos as usize >= BATCH || section + 1 == sections.len() {
                batches.push(begin..section + 1);
                begin = section + 1;
            }
        }
        let break_all = |batch: Range<usize>| {
            let mut rows = Vec::new();
            let mut breaker = Breaker::default();
            for section in batch {
                let photos = sections[section]..end(section);
                breaker.section(&shapes, photos, (width, target, gap), &mut rows);
            }
            rows
        };
        let parts: Vec<Vec<Row>> = match batches.len() {
            0..=1 => batches.into_iter().map(break_all).collect(),
            _ => batches.into_par_iter().map(break_all).collect(),
        };
        let mut rows = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>() + 1);
        let (mut y, mut next) = (0.0, 0);
        for mut row in parts.into_iter().flatten() {
            if sections.get(next) == Some(&row.first) {
                y += heading;
                next += 1;
            }
            row.y = y;
            y += row.height as f64;
            rows.push(row);
        }
        rows.push(Row {
            first: count,
            height: 0.0,
            y,
        });
        Self {
            width,
            height: y,
            target,
            gap,
            heading,
            rows,
            shapes,
            sections,
        }
    }

    /// The most photos that can be in view.
    pub fn most(width: f64, height: f64, target: f64) -> u32 {
        let lowest = target * LOWEST;
        let across = (width / (lowest * NARROWEST as f64)).ceil() + 1.0;
        let down = (height / lowest).ceil() + 2.0;
        (across * down) as u32
    }

    fn count(&self) -> usize {
        self.rows.len() - 1
    }

    /// Space between photos.
    pub fn gap(&self) -> f64 {
        self.gap
    }

    /// The row a photo is in.
    pub fn row_of(&self, index: u32) -> usize {
        let after = self.rows[..self.count()].partition_point(|row| row.first <= index);
        after.saturating_sub(1)
    }

    /// The last row that starts above a point.
    pub fn row_at(&self, y: f64) -> usize {
        let after = self.rows[..self.count()].partition_point(|row| row.y <= y);
        after.saturating_sub(1)
    }

    /// Photos that are at least partly between two heights.
    pub fn between(&self, top: f64, bottom: f64) -> Range<u32> {
        let rows = &self.rows[..self.count()];
        let first = rows.partition_point(|row| row.y + row.height as f64 <= top);
        let end = rows.partition_point(|row| row.y < bottom).max(first);
        self.rows[first].first..self.rows[end].first
    }

    pub fn slot_of(&self, index: u32) -> Area {
        if self.count() == 0 {
            return Area::default();
        }
        let row = self.row_of(index);
        let before = index - self.rows[row].first;
        self.along(row).nth(before as usize).unwrap_or_default()
    }

    pub fn slots(&self, range: Range<u32>) -> Vec<Area> {
        let mut slots = Vec::with_capacity(range.len());
        if range.is_empty() {
            return slots;
        }
        for row in self.row_of(range.start)..self.count() {
            let first = self.rows[row].first;
            if first >= range.end {
                break;
            }
            let skip = range.start.saturating_sub(first) as usize;
            let room = range.len() - slots.len();
            slots.extend(self.along(row).skip(skip).take(room));
        }
        slots
    }

    /// The photos of a row.
    fn along(&self, row: usize) -> impl Iterator<Item = Area> {
        let (row, end) = (&self.rows[row], self.rows[row + 1].first);
        let (y, height) = (row.y, row.height as f64);
        let mut x = 0.0;
        let shapes = &self.shapes[row.first as usize..end as usize];
        shapes.iter().map(move |s| {
            let width = shape(*s) * (height - self.gap) + self.gap;
            x += width;
            Area {
                x: x - width,
                y,
                width,
                height,
            }
        })
    }

    pub fn nearest(&self, x: f64, y: f64) -> u32 {
        if self.count() == 0 {
            return 0;
        }
        let mut at = self.row_at(y);
        // A heading is closer to what's below it.
        let below = at + 1 < self.count();
        if below && y >= self.rows[at].y + self.rows[at].height as f64 {
            at += 1;
        }
        self.nearest_in(at, x)
    }

    fn nearest_in(&self, row: usize, x: f64) -> u32 {
        let (first, end) = (self.rows[row].first, self.rows[row + 1].first);
        let left = |slot: &Area| slot.x + slot.width <= x;
        let before = self.along(row).take_while(left).count() as u32;
        (first + before).min(end - 1)
    }

    pub fn beside(&self, index: u32, down: bool) -> u32 {
        if self.count() == 0 {
            return 0;
        }
        let row = self.row_of(index);
        let to = if down { row + 1 } else { row.wrapping_sub(1) };
        if to >= self.count() {
            return index;
        }
        self.nearest_in(to, self.slot_of(index).middle().0)
    }

    pub fn heading(&self, section: u32) -> Option<Area> {
        let first = *self.sections.get(section as usize)?;
        let row = &self.rows[self.row_of(first)];
        (self.heading > 0.0).then_some(Area {
            x: 0.0,
            y: row.y - self.heading,
            width: self.width,
            height: self.heading,
        })
    }
}

/// Memory for breaking one section after another into rows.
#[derive(Default)]
struct Breaker {
    /// The width of everything up to each photo, if it were one pixel high.
    widths: Vec<f64>,
    /// The least cost of ending a row before each photo, and where the row
    /// starts.
    best: Vec<(f64, u32)>,
}

impl Breaker {
    fn section(
        &mut self,
        shapes: &[f32],
        photos: Range<u32>,
        (width, target, gap): (f64, f64, f64),
        rows: &mut Vec<Row>,
    ) {
        let list = &shapes[photos.start as usize..photos.end as usize];
        self.widths.clear();
        self.widths.push(0.0);
        let mut sum = 0.0;
        self.widths.extend(list.iter().map(|s| {
            sum += shape(*s);
            sum
        }));
        self.best.clear();
        self.best.push((0.0, 0));
        let widths = &self.widths;
        // Photos from one to another fill the width at a height that is the first
        // of these divided by the second, compared to the target.
        let fit = |from: usize, to: usize| {
            let room = width - (to - from) as f64 * gap;
            (room, (widths[to] - widths[from]) * target)
        };
        let is_low = |from, to| {
            let (room, needed) = fit(from, to);
            room < needed * LOWEST
        };
        let is_high = |from, to| {
            let (room, needed) = fit(from, to);
            room > needed * HIGHEST
        };
        // Rows from the first of these on aren't too low, and from the second on
        // they are too high.
        let (mut low, mut high) = (0, 0);
        for end in 1..=list.len() {
            while low + 1 < end && is_low(low, end) {
                low += 1;
            }
            while high < end && !is_high(high, end) {
                high += 1;
            }
            let last = end == list.len();
            let mut best = (f64::INFINITY, 0);
            for start in low..high {
                let (room, needed) = fit(start, end);
                let off = room.max(needed) / room.min(needed) - 1.0;
                let alone = end - start == 1;
                let fine = alone && (list[start] >= PANORAMA || is_low(start, end));
                let cost = if fine { 0.0 } else { off * off };
                let total = self.best[start].0 + cost;
                if total <= best.0 {
                    best = (total, start as u32);
                }
            }
            // Too few to fill the row. Fine at the end, if they'd fill much of
            // it. Everywhere else, only if there's no other way.
            let before = self.best[high..end].iter().map(|b| b.0);
            if last || before.fold(f64::INFINITY, f64::min) + 4.0 < best.0 {
                for (start, before) in (high..end).zip(&self.best[high..]) {
                    let (room, needed) = fit(start, end);
                    let missing = 1.0 - needed / room;
                    let cost = match last {
                        true => 0.03 + missing * 0.12,
                        false => 4.0 + missing,
                    };
                    let total = before.0 + cost;
                    if total <= best.0 {
                        best = (total, start as u32);
                    }
                }
            }
            self.best.push(best);
        }
        let begin = rows.len();
        let mut end = list.len();
        while end > 0 {
            let start = self.best[end].1 as usize;
            let (room, needed) = fit(start, end);
            let height = match is_high(start, end) {
                true => target,
                false => room / needed * target,
            };
            rows.push(Row {
                first: photos.start + start as u32,
                height: (height + gap) as f32,
                y: 0.0,
            });
            end = start;
        }
        rows[begin..].reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f64 = 2400.0;
    const TARGET: f64 = 340.0;
    const HEADING: f64 = 100.0;

    fn random_shapes(count: usize) -> Arc<[f32]> {
        let mut seed = 5u32;
        let shapes = [1.5, 1.333, 0.75, 0.667, 1.0, 1.778, 0.5625, 1.5, 4.2, 9.0];
        (0..count)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                match (seed >> 8) % 100 {
                    n @ 0..90 => shapes[n as usize % 8],
                    n => shapes[8 + n as usize % 2],
                }
            })
            .collect()
    }

    fn rows(shapes: &[f32], sections: &[u32]) -> Rows {
        Rows::new(shapes.into(), sections.into(), WIDTH, TARGET, HEADING)
    }

    /// The photos of each row.
    fn broken(rows: &Rows) -> Vec<Range<u32>> {
        let pairs = rows.rows.windows(2);
        pairs.map(|pair| pair[0].first..pair[1].first).collect()
    }

    #[test]
    fn rows_fill_the_width_with_whole_photos() {
        let shapes = random_shapes(20_000);
        let sections: Vec<u32> = (0..100).map(|i| i * 200).collect();
        let rows = rows(&shapes, &sections);
        let (mut uneven, mut narrow, mut bottom) = (0, 0, 0.0);
        for row in broken(&rows) {
            let slots = rows.slots(row.clone());
            let begins = sections.contains(&row.start);
            let ends = sections.contains(&row.end) || row.end == 20_000;
            let top = bottom + if begins { HEADING } else { 0.0 };
            let height = slots[0].height;
            let mut x = 0.0;
            for (slot, index) in slots.iter().zip(row.clone()) {
                assert!((slot.x - x).abs() < 0.01 && (slot.y - top).abs() < 0.01);
                assert_eq!(slot.height, height);
                assert_eq!(*slot, rows.slot_of(index));
                assert!(rows.slots(row.start..index + 1).last() == Some(slot));
                let shown = (slot.width - rows.gap) / (slot.height - rows.gap);
                assert!((shown - shapes[index as usize] as f64).abs() < 0.01);
                x += slot.width;
            }
            let full = (x - WIDTH).abs() < 0.1;
            assert!(full || x < WIDTH, "{row:?} is {x} wide");
            // Between very wide ones, there may be no other way.
            narrow += (!full && !ends) as usize;
            if row.len() > 1 {
                let part = (height - rows.gap) / TARGET;
                assert!((LOWEST - 0.01..HIGHEST + 0.01).contains(&part), "{part}");
                uneven += !(0.8..1.25).contains(&part) as usize;
            }
            bottom = top + height;
        }
        assert!((bottom - rows.height).abs() < 0.01);
        let all = rows.count();
        assert!(uneven * 12 < all, "{uneven} of {all} rows are uneven");
        assert!(narrow * 25 < all, "{narrow} of {all} rows are narrow");
    }

    #[test]
    fn a_panorama_gets_a_row_to_itself() {
        let shapes = [1.5, 1.5, 1.5, 1.5, 5.5, 0.75, 1.5, 1.5, 1.5, 1.5];
        let rows = rows(&shapes, &[0]);
        assert!(broken(&rows).contains(&(4..5)), "{:?}", broken(&rows));
        assert!((rows.slot_of(4).width - WIDTH).abs() < 0.1);
        // Unless that would make it much higher than everything else.
        let shapes = shapes.map(|s| if s == 5.5 { 2.5 } else { s });
        let rows = self::rows(&shapes, &[0]);
        assert!(!broken(&rows).contains(&(4..5)), "{:?}", broken(&rows));
    }

    #[test]
    fn few_photos_keep_their_size() {
        for shapes in [&[1.5][..], &[0.75, 0.75], &[0.1], &[1.5, 1.0, 1.5]] {
            let rows = rows(shapes, &[0]);
            let slot = rows.slot_of(0);
            assert!((slot.height - rows.gap - TARGET).abs() < 0.01, "{shapes:?}");
            assert!((rows.height - slot.height - HEADING).abs() < 0.01);
        }
        let rows = rows(&[40.0], &[0]);
        assert!((rows.slot_of(0).width - WIDTH).abs() < 0.1);
    }

    #[test]
    fn finds_what_is_where() {
        let shapes = random_shapes(5000);
        let rows = rows(&shapes, &[0, 7, 8, 1000, 1001, 4999]);
        for index in 0..5000 {
            let (x, y) = rows.slot_of(index).middle();
            assert_eq!(rows.nearest(x, y), index);
            for (top, bottom) in [(y - 1.0, y + 1.0), (y - 500.0, y + 500.0)] {
                let seen = rows.between(top, bottom);
                assert!(seen.contains(&index));
                let touches = |index: u32| {
                    let slot = rows.slot_of(index);
                    slot.y < bottom && slot.y + slot.height > top
                };
                assert!(touches(seen.start) && touches(seen.end - 1));
                assert!(seen.start == 0 || !touches(seen.start - 1));
                assert!(seen.end == 5000 || !touches(seen.end));
            }
            for down in [true, false] {
                let to = rows.beside(index, down);
                let (from, to) = (rows.slot_of(index), rows.slot_of(to));
                let end = if down { rows.height } else { HEADING };
                let edge = if down { from.y + from.height } else { from.y };
                assert!(from.y != to.y || (edge - end).abs() < 0.01);
                assert!(from.y == to.y || (to.y > from.y) == down);
            }
        }
        let heading = rows.heading(3).unwrap();
        assert!((heading.y + heading.height - rows.slot_of(1000).y).abs() < 1e-6);
        assert!(rows.heading(6).is_none());
        // Over several rows, from the middle of one.
        let slots = rows.slots(503..777);
        let each: Vec<Area> = (503..777).map(|i| rows.slot_of(i)).collect();
        assert_eq!(slots, each);
        assert_eq!(rows.nearest(0.0, heading.y + 1.0), 1000);
        assert_eq!(rows.between(-900.0, -10.0), 0..0);
        assert_eq!(rows.between(1e9, 2e9), 5000..5000);
    }

    #[test]
    fn nothing_at_all_works() {
        let rows = rows(&[], &[]);
        assert_eq!((rows.height, rows.nearest(5.0, 5.0)), (0.0, 0));
        assert_eq!(rows.between(0.0, 100.0), 0..0);
        assert!(rows.slots(0..0).is_empty() && rows.heading(0).is_none());
    }
}
