//! Where each photo goes, in squares or in rows of their own proportions.

use crate::rows::Rows;
use std::{ops::Range, sync::Arc};

/// Part of a target, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    pub fn middle(&self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// The part that's also in another area.
    pub fn within(&self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let right = (self.x + self.width).min(other.x + other.width);
        let bottom = (self.y + self.height).min(other.y + other.height);
        Self {
            x,
            y,
            width: (right - x).max(0.0),
            height: (bottom - y).max(0.0),
        }
    }

    /// Part of the way to another area.
    pub fn towards(&self, other: Self, part: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * part;
        Self {
            x: mix(self.x, other.x),
            y: mix(self.y, other.y),
            width: mix(self.width, other.width),
            height: mix(self.height, other.height),
        }
    }

    /// Everything in it made larger, then moved.
    pub fn placed(&self, scale: f64, (x, y): (f64, f64)) -> Self {
        Self {
            x: x + self.x * scale,
            y: y + self.y * scale,
            width: self.width * scale,
            height: self.height * scale,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Plan {
    /// So many photos per row, all cut to squares.
    Squares {
        cols: u32,
        /// Room below each for a caption, as a part of its size.
        caption: f64,
    },
    /// Whole photos, as high as `Rows` made them for a certain size.
    Rows(Arc<Rows>),
}

/// All photos in one arrangement, in physical pixels.
#[derive(Clone, Debug)]
pub struct Layout {
    pub plan: Plan,
    /// Width of a square, or about how high a row is.
    pub cell: f64,
    /// The top left corner. Far off screen for large libraries, hence f64.
    pub x: f64,
    pub y: f64,
    pub alpha: f64,
}

impl Layout {
    pub fn is_rows(&self) -> bool {
        matches!(self.plan, Plan::Rows(_))
    }

    /// How high a row of squares is.
    fn row(&self, caption: f64) -> f64 {
        self.cell * (1.0 + caption)
    }

    /// How much larger rows are than they were made.
    fn scale(&self, rows: &Rows) -> f64 {
        self.cell / rows.target
    }

    /// Photos that touch the viewport.
    pub fn visible(&self, height: f64, count: u32) -> Range<u32> {
        match &self.plan {
            Plan::Squares { cols, caption } => {
                let row = self.row(*caption);
                let first = (-self.y / row).floor().max(0.0) as u64;
                let last = ((height - self.y) / row).ceil().max(0.0) as u64;
                let clamp = |row: u64| (row * *cols as u64).min(count as u64) as u32;
                clamp(first)..clamp(last)
            }
            Plan::Rows(rows) => {
                let scale = self.scale(rows);
                rows.between(-self.y / scale, (height - self.y) / scale)
            }
        }
    }

    /// Space between photos.
    pub fn gap(&self) -> f64 {
        gap(self.cell)
    }

    /// Where a photo is, with the space to the right of it and below.
    pub fn slot_of(&self, index: u32) -> Area {
        match &self.plan {
            Plan::Squares { cols, caption } => Area {
                x: self.x + (index % cols) as f64 * self.cell,
                y: self.y + (index / cols) as f64 * self.row(*caption),
                width: self.cell,
                height: self.cell,
            },
            Plan::Rows(rows) => rows
                .slot_of(index)
                .placed(self.scale(rows), (self.x, self.y)),
        }
    }

    /// The same for all photos in a range, which takes less time.
    pub fn slots(&self, range: Range<u32>) -> Vec<Area> {
        match &self.plan {
            Plan::Squares { .. } => range.map(|index| self.slot_of(index)).collect(),
            Plan::Rows(rows) => {
                let scale = self.scale(rows);
                let slots = rows.slots(range).into_iter();
                slots.map(|s| s.placed(scale, (self.x, self.y))).collect()
            }
        }
    }

    /// Where a photo itself is.
    pub fn place_of(&self, index: u32) -> Area {
        let slot = self.slot_of(index);
        Area {
            width: slot.width - self.gap(),
            height: slot.height - self.gap(),
            ..slot
        }
    }

    pub fn center_of(&self, index: u32) -> (f64, f64) {
        self.slot_of(index).middle()
    }

    /// The photo closest to a point, in the row that's there.
    pub fn nearest(&self, x: f64, y: f64, count: u32) -> u32 {
        let last = count.saturating_sub(1);
        match &self.plan {
            Plan::Squares { cols, caption } => {
                let row = (y - self.y) / self.row(*caption);
                let row = row.clamp(0.0, (last / cols) as f64) as u32;
                let col = ((x - self.x) / self.cell).clamp(0.0, (cols - 1) as f64) as u32;
                (row * cols + col).min(last)
            }
            Plan::Rows(rows) => {
                let scale = self.scale(rows);
                rows.nearest((x - self.x) / scale, (y - self.y) / scale)
            }
        }
    }

    pub fn hit(&self, x: f64, y: f64, count: u32) -> Option<u32> {
        if count == 0 {
            return None;
        }
        let index = self.nearest(x, y, count);
        let mut slot = self.slot_of(index);
        if let Plan::Squares { caption, .. } = self.plan {
            slot.height = self.row(caption);
        }
        slot.contains(x, y).then_some(index)
    }

    /// The photo in the row above or below, in line with this one. The same one
    /// if there is none.
    pub fn beside(&self, index: u32, down: bool, count: u32) -> u32 {
        match &self.plan {
            Plan::Squares { cols, .. } => {
                let to = match down {
                    true => index.checked_add(*cols).filter(|to| *to < count),
                    false => index.checked_sub(*cols),
                };
                to.unwrap_or(if down { count.saturating_sub(1) } else { 0 })
            }
            Plan::Rows(rows) => rows.beside(index, down),
        }
    }

    /// The heading of a section, if there's room for them.
    pub fn heading(&self, section: u32) -> Option<Area> {
        match &self.plan {
            Plan::Squares { .. } => None,
            Plan::Rows(rows) => {
                let heading = rows.heading(section)?;
                Some(heading.placed(self.scale(rows), (self.x, self.y)))
            }
        }
    }

    /// Where the caption of a photo goes, if they have one.
    pub fn caption(&self, index: u32) -> Option<Area> {
        match self.plan {
            Plan::Squares { caption, .. } if caption > 0.0 => {
                let slot = self.slot_of(index);
                Some(Area {
                    y: slot.y + slot.height - self.gap(),
                    width: slot.width - self.gap(),
                    height: self.cell * caption,
                    ..slot
                })
            }
            _ => None,
        }
    }

    pub fn size(&self, count: u32) -> (f64, f64) {
        match &self.plan {
            Plan::Squares { cols, caption } => {
                let rows = count.div_ceil(*cols) as f64;
                (*cols as f64 * self.cell, rows * self.row(*caption))
            }
            Plan::Rows(rows) => {
                let scale = self.scale(rows);
                (rows.width * scale, rows.height * scale)
            }
        }
    }
}

/// Space between photos of a size.
pub fn gap(cell: f64) -> f64 {
    (cell * 0.04).clamp(0.0, 6.0).floor()
}

/// A single row of photos.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strip {
    /// The position in the middle. Can be between two photos.
    pub position: f64,
    /// Where it goes. Cells are as high as it is.
    pub area: Area,
    /// How much of it can be seen, from 0 to 1.
    pub alpha: f64,
}

impl Strip {
    /// Where photos are inside the strip's area.
    pub fn layout(&self) -> Layout {
        let cell = self.area.height;
        Layout {
            plan: Plan::Squares {
                cols: u32::MAX,
                caption: 0.0,
            },
            cell,
            x: self.area.width / 2.0 - (self.position + 0.5) * cell,
            y: 0.0,
            alpha: self.alpha,
        }
    }

    pub fn visible(&self, count: u32) -> Range<u32> {
        let layout = self.layout();
        let left = -layout.x / layout.cell;
        let end = (left + self.area.width / layout.cell).ceil().max(0.0) as u32;
        (left.floor().max(0.0) as u32).min(count)..end.min(count)
    }

    /// The photo at a place on the target.
    pub fn hit(&self, x: f64, y: f64, count: u32) -> Option<u32> {
        let hit = || self.layout().hit(x - self.area.x, y - self.area.y, count);
        self.area.contains(x, y).then(hit).flatten()
    }
}
