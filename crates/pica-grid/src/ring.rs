//! Which photos are in a GPU texture, and where.
//!
//! The visible photos are always one contiguous run of the current view, so a
//! photo's slot is its position modulo the capacity. Two photos can only want
//! the same slot if they are a whole capacity apart, which is never on screen
//! at once. That removes eviction, lookup tables and fragmentation.

use std::ops::Range;

#[derive(Debug)]
pub struct Ring {
    capacity: u32,
    resident: Range<u32>,
}

impl Ring {
    pub fn new(capacity: u32) -> Self {
        Self {
            capacity,
            resident: 0..0,
        }
    }

    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    pub fn resident(&self) -> Range<u32> {
        self.resident.clone()
    }

    /// Forgets everything outside a range.
    pub fn keep(&mut self, range: Range<u32>) {
        let start = self.resident.start.max(range.start);
        let end = self.resident.end.min(range.end);
        self.resident = if start < end { start..end } else { 0..0 };
    }

    /// Makes `want` resident and returns the runs that have to be uploaded.
    pub fn request(&mut self, want: Range<u32>) -> [Range<u32>; 2] {
        assert!(
            want.len() as u32 <= self.capacity,
            "{want:?} exceeds {}",
            self.capacity
        );
        let none = 0..0;
        if want.is_empty() {
            return [none.clone(), none];
        }
        let resident = &mut self.resident;
        if resident.start == resident.end || want.start > resident.end || want.end < resident.start
        {
            *resident = want.clone();
            return [want, none];
        }
        let before = want.start..resident.start.max(want.start);
        if !before.is_empty() {
            resident.start = want.start;
            resident.end = resident.end.min(resident.start + self.capacity);
        }
        let after = resident.end.min(want.end)..want.end;
        if !after.is_empty() {
            resident.end = want.end;
            resident.start = resident
                .start
                .max(resident.end.saturating_sub(self.capacity));
        }
        [before, after]
    }
}

/// How much of `ready` to make resident now, given a limit on uploads.
///
/// Grows outward from what is resident, or from the middle when starting over.
pub fn grow(resident: Range<u32>, ready: Range<u32>, limit: u32) -> Range<u32> {
    let apart =
        resident.start == resident.end || resident.end < ready.start || resident.start > ready.end;
    let (start, end) = if apart {
        let middle = ready.start + (ready.end - ready.start) / 2;
        (middle, middle)
    } else {
        (resident.start.max(ready.start), resident.end.min(ready.end))
    };
    let (room_before, room_after) = (start - ready.start, ready.end - end);
    let after = room_after.min(limit.div_ceil(2).max(limit.saturating_sub(room_before)));
    let before = room_before.min(limit - after);
    start - before..end + after
}

/// How slots are arranged in a texture array of square pages.
#[derive(Clone, Copy, Debug)]
pub struct Pages {
    pub per_row: u32,
    pub rows: u32,
}

/// A rectangle of slots in one page, holding consecutive photos row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Rect {
    pub page: u32,
    pub col: u32,
    pub row: u32,
    pub cols: u32,
    pub rows: u32,
    pub photos: Range<u32>,
}

impl Pages {
    /// Splits a run into as few rectangles as possible.
    pub fn rects(&self, run: Range<u32>, capacity: u32) -> Vec<Rect> {
        let mut rects = Vec::new();
        let mut at = run.start;
        while at < run.end {
            let slot = at % capacity;
            let (row, col) = (slot / self.per_row, slot % self.per_row);
            let left = run.end - at;
            let (cols, rows) = if col == 0 && left >= self.per_row {
                (
                    self.per_row,
                    (left / self.per_row).min(self.rows - row % self.rows),
                )
            } else {
                (left.min(self.per_row - col), 1)
            };
            rects.push(Rect {
                page: row / self.rows,
                col,
                row: row % self.rows,
                cols,
                rows,
                photos: at..at + cols * rows,
            });
            at += cols * rows;
        }
        rects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replays random movement against a model of the texture's contents.
    #[test]
    fn slots_always_hold_the_photos_on_screen() {
        let pages = Pages {
            per_row: 8,
            rows: 4,
        };
        let mut ring = Ring::new(96);
        let mut slots = vec![u32::MAX; 96];
        let mut seed = 7u32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        };
        let mut start = 500u32;
        for step in 0..20_000 {
            start = match random(10) {
                0 => random(5000),
                1..=5 => start + random(20),
                _ => start.saturating_sub(random(20)),
            };
            let want = start..start + random(97);
            let mut uploaded = 0;
            if random(8) == 0 {
                // The view changed, except for a part of it.
                let kept = start.saturating_sub(random(40))..start + random(60);
                for slot in slots.iter_mut().filter(|p| !kept.contains(p)) {
                    *slot = u32::MAX;
                }
                ring.keep(kept);
            }
            for run in ring.request(want.clone()) {
                for rect in pages.rects(run, 96) {
                    assert!(rect.col + rect.cols <= 8 && rect.row + rect.rows <= 4);
                    for (i, photo) in rect.photos.clone().enumerate() {
                        let i = i as u32;
                        let row = rect.page * 4 + rect.row + i / rect.cols;
                        slots[(row * 8 + rect.col + i % rect.cols) as usize] = photo;
                        uploaded += 1;
                    }
                }
            }
            assert!(uploaded <= want.len(), "step {step} uploaded too much");
            for photo in want.clone().chain(ring.resident()) {
                assert_eq!(slots[(photo % 96) as usize], photo, "step {step} {want:?}");
            }
        }
    }

    #[test]
    fn growing_stays_within_the_limit_and_finishes() {
        for resident in [
            0..0,
            900..1500,
            1500..2500,
            1800..9000,
            100..5000,
            7000..8000,
        ] {
            let ready = 1000..2000;
            let mut have = resident.clone();
            for round in 0.. {
                let next = grow(have.clone(), ready.clone(), 64);
                assert!(next.start >= ready.start && next.end <= ready.end);
                let new = next.clone().filter(|p| !have.contains(p)).count();
                assert!(new <= 64, "{resident:?}: {new} uploads");
                if next == ready {
                    break;
                }
                assert!(new > 0 && round < 40, "{resident:?} is stuck at {next:?}");
                have = next;
            }
        }
        assert_eq!(grow(5..9, 7..7, 64), 7..7);
    }

    #[test]
    fn a_full_screen_takes_few_copies() {
        let pages = Pages {
            per_row: 256,
            rows: 256,
        };
        assert!(pages.rects(1000..101_000, 262_144).len() <= 5);
    }
}
