//! Where every photo is on screen, for any scroll position and zoom.
//!
//! Zoom is continuous, but the grid only has a whole number of columns. Between
//! two column counts both layouts are drawn at the same cell size and
//! cross-faded, each keeping the photo under the cursor in place.

use crate::{
    layout::{Area, Layout, Plan},
    map::Map,
    rows::Rows,
    timeline::Timeline,
};
use std::{cell::OnceCell, sync::Arc};

/// How photos are arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    /// Squares, from huge ones to a whole library at once.
    #[default]
    Squares,
    /// Whole photos in rows, with a heading above each section. Squares when
    /// they're too small for that.
    Rows,
    /// Large squares with a caption below each.
    Cards,
    /// Piles on a line of time. This one is different from all others, so it has a
    /// [`Timeline`] instead of a layout.
    Timeline,
    /// Where they were taken. It has a [`Map`] instead.
    Map,
}

/// Cell sizes the grid settles on, in points. The smallest shows about 90K
/// photos at once on a 14" MacBook Pro.
const SQUARES: [f64; 11] = [
    4.0, 8.0, 12.0, 20.0, 32.0, 56.0, 80.0, 120.0, 180.0, 280.0, 420.0,
];
/// How many of them are too small for rows.
const SMALL: usize = 6;
/// How high rows are.
const ROWS: [f64; 5] = [76.0, 110.0, 170.0, 250.0, 380.0];
const CARDS: [f64; 4] = [150.0, 210.0, 290.0, 400.0];
/// The sizes to start with.
const START: [f64; 5] = [120.0, 170.0, 210.0, 120.0, 120.0];
/// How high headings and captions are.
const HEADING: f64 = 56.0;
const CAPTION: f64 = 50.0;
/// How long it takes to change to another style, in seconds.
const CHANGE: f64 = 0.2;
/// The most photos to fade out then.
pub const MOST_FADING: u32 = 2048;

/// What the camera has to know about the photos.
#[derive(Clone, Default)]
pub struct Contents {
    pub count: u32,
    /// Width divided by height of each. All are square if there are none.
    pub shapes: Arc<[f32]>,
    /// The first position of each section. Without any, there are no headings.
    pub sections: Arc<[u32]>,
}

impl From<u32> for Contents {
    fn from(count: u32) -> Self {
        Self {
            count,
            ..Self::default()
        }
    }
}

#[derive(Debug)]
pub struct Level {
    pub cell: f64,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    Squares { cols: u32, caption: f64 },
    Rows(OnceCell<Arc<Rows>>),
}

/// The step from one style to another.
struct Change {
    from: Option<Layout>,
    /// From 0 to 1.
    done: f64,
}

pub struct Camera {
    pub timeline: Timeline,
    pub map: Map,
    contents: Contents,
    style: Style,
    width: f64,
    height: f64,
    /// How much of the height something else covers, at the bottom.
    covered: f64,
    scale: f64,
    levels: Vec<Level>,
    /// The size last settled on in each style, in pixels. A narrow window may not
    /// have it.
    wanted: [f64; 5],
    cell: f64,
    /// The photo held in place, and where its center is on screen.
    anchor: u32,
    anchor_x: f64,
    anchor_y: f64,
    settling_to: Option<usize>,
    gesture: bool,
    change: Option<Change>,
}

/// Starts and ends slowly.
fn smooth(part: f64) -> f64 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// How much is left of what's behind something that is fading in. If that covers
/// everything, all of it can stay. Otherwise it has to be gone at the end.
fn behind(part: f64) -> f64 {
    1.0 - smooth(part * 2.0 - 1.0)
}

fn levels(style: Style, width: f64, scale: f64) -> Vec<Level> {
    let mut levels: Vec<Level> = Vec::new();
    let mut last = u32::MAX;
    let (squares, captions) = match style {
        Style::Squares | Style::Timeline | Style::Map => (&SQUARES[..], 0.0),
        Style::Rows => (&SQUARES[..SMALL], 0.0),
        Style::Cards => (&CARDS[..], CAPTION * scale),
    };
    for points in squares {
        let cols = (width / (points * scale)).round().max(1.0) as u32;
        if cols < last {
            let cell = width / cols as f64;
            let caption = captions / cell;
            let kind = Kind::Squares { cols, caption };
            levels.push(Level { cell, kind });
            last = cols;
        }
    }
    if style == Style::Rows {
        for (i, points) in ROWS.into_iter().enumerate() {
            let cell = points * scale;
            let larger = levels.last().is_none_or(|level| level.cell < cell * 0.9);
            // Rows of one photo each aren't worth it.
            if larger && (i == 0 || cell < width * 0.6) {
                let kind = Kind::Rows(OnceCell::new());
                levels.push(Level { cell, kind });
            }
        }
    }
    levels
}

impl Camera {
    pub fn new(contents: impl Into<Contents>, width: f64, height: f64, scale: f64) -> Self {
        let mut camera = Self {
            timeline: Timeline::new(),
            map: Map::new(),
            contents: contents.into(),
            style: Style::default(),
            width: 0.0,
            height: 0.0,
            covered: 0.0,
            scale,
            levels: Vec::new(),
            wanted: START.map(|points| points * scale),
            cell: 0.0,
            anchor: 0,
            anchor_x: 0.0,
            anchor_y: 0.0,
            settling_to: None,
            gesture: false,
            change: None,
        };
        camera.resize(width, height, scale);
        camera
    }

    pub fn resize(&mut self, width: f64, height: f64, scale: f64) {
        let (width, height) = (width.max(1.0), height.max(1.0));
        let center = self.height / 2.0;
        self.levels = levels(self.style, width, scale);
        self.width = width;
        self.height = height;
        self.scale = scale;
        self.anchor_y += height / 2.0 - center;
        self.timeline.resize(width, height, scale);
        self.map.resize(width, height, scale);
        let wanted = self.wanted;
        self.set_level(self.level_near(wanted[self.style as usize]));
        self.wanted = wanted;
    }

    /// Leaves room below the last photo for something that covers the bottom, in
    /// pixels.
    pub fn set_covered(&mut self, covered: f64) {
        if self.covered != covered {
            self.covered = covered;
            self.timeline.set_covered(covered);
            self.map.set_covered(covered);
            self.scroll_by(0.0);
        }
    }

    pub fn style(&self) -> Style {
        self.style
    }

    /// Whether photos are somewhere by what they are, and not by their number.
    fn is_free(&self) -> bool {
        matches!(self.style, Style::Timeline | Style::Map)
    }

    /// Arranges photos in another way. The one in the middle stays there.
    pub fn set_style(&mut self, style: Style) {
        if style == self.style {
            return;
        }
        let was_free = self.is_free();
        if was_free && !self.at_top() {
            // All of it is no place, so then the others stay where they were.
            self.anchor = self.center();
            self.anchor_y = self.height / 2.0;
        }
        if style == Style::Timeline {
            let photo = (!self.at_top()).then(|| self.center());
            self.timeline.enter(photo);
        }
        self.style = style;
        let (before, at_top) = (self.layout(), self.at_top());
        self.rest();
        self.levels = levels(style, self.width, self.scale);
        self.cell = self.levels[self.level_near(self.wanted[style as usize])].cell;
        (self.settling_to, self.gesture) = (None, false);
        if at_top {
            self.go_to_top();
        }
        self.rest();
        let few = before.visible(self.height, self.count()).len() as u32 <= MOST_FADING;
        let both = few && !was_free && !self.is_free();
        self.change = Some(Change {
            from: both.then_some(before),
            done: 0.0,
        });
    }

    pub fn count(&self) -> u32 {
        self.contents.count
    }

    /// Whether the first photo is in view, as far down as it goes. On the timeline and
    /// the map, whether all of them are.
    pub fn at_top(&self) -> bool {
        match self.style {
            Style::Timeline => self.timeline.is_whole(),
            Style::Map => self.map.is_whole(),
            _ => self.layout().y > -0.5,
        }
    }

    fn go_to_top(&mut self) {
        (self.anchor, self.anchor_x, self.anchor_y) = (0, 0.0, f64::MAX);
    }

    /// Changes which photos there are. The photo that was at the first position
    /// of `moved` is now at the second, and stays where it is on screen. Without
    /// one, goes to the top.
    pub fn relist(&mut self, contents: impl Into<Contents>, moved: Option<(u32, u32)>) {
        if let Some((from, to)) = moved {
            (self.anchor_x, self.anchor_y) = self.layout().center_of(from);
            self.anchor = to;
        } else {
            self.go_to_top();
        }
        if let Some(change) = &mut self.change {
            // Those were other photos.
            change.from = None;
        }
        self.contents = contents.into();
        for level in &mut self.levels {
            if let Kind::Rows(rows) = &mut level.kind {
                rows.take();
            }
        }
        if moved.is_none() || self.level_at_rest().is_some() {
            self.rest();
        }
    }

    pub fn levels(&self) -> &[Level] {
        &self.levels
    }

    /// The most photos that can be in view in any style, while cells are between
    /// two sizes.
    pub fn most_visible(&self, min_cell: f64, max_cell: f64) -> u32 {
        let mut most = self.most_squares(min_cell, max_cell);
        let levels = levels(Style::Rows, self.width, self.scale);
        for (i, level) in levels.iter().enumerate() {
            // Rows are also drawn while they fade in.
            let start = levels[i.saturating_sub(1)].cell;
            let end = levels.get(i + 1).map_or(level.cell, |next| next.cell);
            let rows = matches!(level.kind, Kind::Rows(_));
            if rows && start <= max_cell && end >= min_cell {
                most = most.max(Rows::most(self.width, self.height, start.max(min_cell)));
            }
        }
        most
    }

    /// The same for squares only.
    pub fn most_squares(&self, min_cell: f64, max_cell: f64) -> u32 {
        let mut most = 1;
        for style in [Style::Squares, Style::Cards] {
            let levels = levels(style, self.width, self.scale);
            for (i, level) in levels.iter().enumerate() {
                // A layout is drawn from its own cell size up to the next one's.
                let end = levels.get(i + 1).map_or(level.cell, |next| next.cell);
                let cell = level.cell.max(min_cell);
                if let Kind::Squares { cols, .. } = level.kind
                    && level.cell <= max_cell
                    && end >= min_cell
                {
                    // One row cut off at each end, and one more because the two
                    // layouts of a zoom don't start on the same photo.
                    let rows = (self.height / cell).ceil() as u32 + 2;
                    most = most.max(rows * cols);
                }
            }
        }
        most
    }

    /// How many square pieces, as high as a row, all that's in view adds up to.
    /// Enough for most libraries, but photos can be so narrow that it isn't.
    pub fn pieces_in_rows(&self, min_cell: f64, max_cell: f64) -> u32 {
        let levels = levels(Style::Rows, self.width, self.scale);
        let rows = levels.iter().filter(|level| {
            matches!(level.kind, Kind::Rows(_)) && (min_cell..=max_cell).contains(&level.cell)
        });
        let pieces = |cell: f64| self.width / cell * (self.height / cell + 2.0) * 1.8;
        rows.map(|level| pieces(level.cell).ceil() as u32)
            .max()
            .unwrap_or(1)
    }

    /// Current cell size in physical pixels.
    pub fn cell(&self) -> f64 {
        self.cell
    }

    pub fn is_animating(&self) -> bool {
        self.settling_to.is_some() || self.change.is_some()
    }

    /// How much of the style there is, from 0 to 1.
    pub fn there(&self) -> f64 {
        self.change.as_ref().map_or(1.0, |c| smooth(c.done))
    }

    pub fn nearest_level(&self) -> usize {
        self.level_near(self.cell)
    }

    fn level_near(&self, cell: f64) -> usize {
        let distance = |l: &Level| (l.cell / cell).ln().abs();
        (0..self.levels.len())
            .min_by(|&a, &b| distance(&self.levels[a]).total_cmp(&distance(&self.levels[b])))
            .unwrap_or(0)
    }

    /// Jumps to a zoom level without animating.
    pub fn set_level(&mut self, level: usize) {
        self.cell = self.levels[level].cell;
        self.wanted[self.style as usize] = self.cell;
        self.change = None;
        self.settling_to = None;
        self.gesture = false;
        self.rest();
    }

    /// Animates to the level `steps` away from the nearest one.
    pub fn step_level(&mut self, steps: isize, x: f64, y: f64) {
        let factor = 2.0f64.powi(steps as i32);
        match self.style {
            Style::Timeline => return self.timeline.zoom_to(factor, x),
            Style::Map => return self.map.zoom_to(factor, x, y),
            _ => {}
        }
        let from = self.settling_to.unwrap_or_else(|| self.nearest_level());
        let to = from.saturating_add_signed(steps).min(self.levels.len() - 1);
        self.change = None;
        self.hold(x, y);
        self.settling_to = Some(to);
    }

    /// Goes on by so many pixels. Negative is down, to older photos.
    pub fn scroll_by(&mut self, dy: f64) {
        match self.style {
            Style::Timeline => return self.timeline.pan(-dy),
            Style::Map => return self.map.pan(0.0, dy),
            _ => {}
        }
        let before = self.layout().y;
        self.anchor_y += dy;
        if self.level_at_rest().is_some() {
            self.rest();
        } else {
            self.keep_anchor_in_view();
        }
        let moved = self.layout().y - before;
        if let Some(from) = self.change.as_mut().and_then(|c| c.from.as_mut()) {
            from.y += moved;
        }
    }

    /// Centers a photo vertically.
    pub fn jump_to(&mut self, index: u32) {
        match self.style {
            Style::Timeline => return self.timeline.jump_to(index),
            Style::Map => return self.map.go_to(index),
            _ => {}
        }
        self.change = None;
        self.anchor = index.min(self.count().saturating_sub(1));
        self.anchor_y = self.height / 2.0;
        if self.level_at_rest().is_some() {
            self.rest();
        }
    }

    /// Scrolls just far enough to show all of a photo.
    pub fn reveal(&mut self, index: u32) {
        match self.style {
            Style::Timeline => return self.timeline.reveal(index),
            Style::Map => return self.map.reveal(index),
            _ => {}
        }
        let layout = self.layout();
        let slot = layout.slot_of(index);
        let caption = layout.caption(index).map_or(0.0, |area| area.height);
        let bottom = slot.y + slot.height + caption;
        let height = self.height - self.covered;
        if slot.y < 0.0 || slot.height > height {
            self.scroll_by(-slot.y);
        } else if bottom > height {
            self.scroll_by((height - bottom).max(-slot.y));
        }
    }

    /// Zooms by a factor, keeping the photo under the cursor in place.
    pub fn zoom_by(&mut self, factor: f64, x: f64, y: f64) {
        match self.style {
            Style::Timeline => return self.timeline.zoom_by(factor, x),
            Style::Map => return self.map.zoom_by(factor, x, y),
            _ => {}
        }
        if !self.gesture {
            self.change = None;
            self.hold(x, y);
            self.gesture = true;
        }
        self.settling_to = None;
        let (min, max) = (self.levels[0].cell, self.levels[self.levels.len() - 1].cell);
        let cell = (self.cell * factor).clamp(min, max);
        self.scale_to(cell, y);
    }

    pub fn end_zoom(&mut self) {
        if self.is_free() {
            return;
        }
        self.gesture = false;
        self.settling_to = Some(self.nearest_level());
    }

    /// Advances animations. Returns whether another frame is needed.
    pub fn tick(&mut self, seconds: f64) -> bool {
        if let Some(change) = &mut self.change {
            change.done += seconds / CHANGE;
            if change.done >= 1.0 {
                self.change = None;
            }
        }
        match self.style {
            Style::Timeline => return self.timeline.tick(seconds) || self.change.is_some(),
            Style::Map => return self.map.tick(seconds) || self.change.is_some(),
            _ => {}
        }
        let Some(level) = self.settling_to else {
            return self.change.is_some();
        };
        let target = self.levels[level].cell;
        let remaining = (target / self.cell).ln();
        if remaining.abs() < 0.001 {
            self.set_level(level);
            return self.change.is_some();
        }
        let step = (remaining * (1.0 - (-seconds * 14.0).exp())).exp();
        self.scale_to(self.cell * step, self.anchor_y);
        true
    }

    /// The layouts to draw, back to front. One at rest, two while zooming or
    /// changing to another style.
    pub fn layouts(&self) -> (Layout, Option<Layout>) {
        let Some(change) = &self.change else {
            return self.zoomed();
        };
        let new = Layout {
            alpha: smooth(change.done),
            ..self.layout()
        };
        match &change.from {
            None => (new, None),
            Some(old) => {
                let old = Layout {
                    alpha: behind(change.done),
                    ..old.clone()
                };
                (old, Some(new))
            }
        }
    }

    /// The layout that's seen most, or soon will be.
    pub fn layout(&self) -> Layout {
        let (back, front) = self.zoomed();
        front.filter(|f| f.alpha > 0.5).unwrap_or(back)
    }

    fn zoomed(&self) -> (Layout, Option<Layout>) {
        let above = self
            .levels
            .iter()
            .position(|l| l.cell > self.cell * (1.0 + 1e-9))
            .unwrap_or(self.levels.len());
        let below = above.saturating_sub(1);
        let mut back = self.layout_at(below, 1.0);
        if above == self.levels.len() || self.level_at_rest().is_some() {
            return (back, None);
        }
        let (small, large) = (self.levels[below].cell, self.levels[above].cell);
        let part = (self.cell / small).ln() / (large / small).ln();
        let front = self.layout_at(above, smooth(part));
        if front.is_rows() {
            back.alpha = behind(part);
        }
        (back, Some(front))
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<u32> {
        match self.style {
            Style::Timeline => self.timeline.hit(x, y),
            Style::Map => self.map.position_of(self.map.hit(x, y)?),
            _ => self.layout().hit(x, y, self.count()),
        }
    }

    /// Where a photo itself is.
    pub fn place_of(&self, index: u32) -> Area {
        match self.style {
            Style::Timeline => self.timeline.place_of(index),
            Style::Map => self.map.place_of(index),
            _ => self.layout().place_of(index),
        }
    }

    /// Ends all movement on the timeline or the map, while something else is in
    /// front of it.
    pub fn land(&mut self) {
        match self.style {
            Style::Timeline => self.timeline.land(),
            Style::Map => self.map.land(),
            _ => {}
        }
    }

    /// The photo at the middle of the viewport.
    pub fn center(&self) -> u32 {
        match self.style {
            Style::Timeline => return self.timeline.center(),
            Style::Map => return self.map.center(),
            _ => {}
        }
        self.hit(self.width / 2.0, self.height / 2.0)
            .unwrap_or(self.anchor)
    }

    /// The photo that tells how far down this is: the first at the top, the last
    /// at the bottom, and in between the one that's as far down the screen.
    pub fn progress(&self) -> u32 {
        let layout = self.layout();
        let most = layout.size(self.count()).1 - (self.height - self.covered);
        let part = if most > 0.0 { -layout.y / most } else { 0.0 };
        layout.nearest(self.width * part, self.height * part, self.count())
    }

    fn plan(&self, level: usize) -> Plan {
        match &self.levels[level].kind {
            &Kind::Squares { cols, caption } => Plan::Squares { cols, caption },
            Kind::Rows(rows) => {
                let make = || {
                    let mut shapes = self.contents.shapes.clone();
                    if shapes.len() != self.count() as usize {
                        shapes = vec![1.0; self.count() as usize].into();
                    }
                    let sections = self.contents.sections.clone();
                    let heading = match sections.is_empty() {
                        true => 0.0,
                        false => HEADING * self.scale,
                    };
                    let target = self.levels[level].cell;
                    Arc::new(Rows::new(shapes, sections, self.width, target, heading))
                };
                Plan::Rows(rows.get_or_init(make).clone())
            }
        }
    }

    fn layout_at(&self, level: usize, alpha: f64) -> Layout {
        let mut layout = Layout {
            plan: self.plan(level),
            cell: self.cell,
            x: 0.0,
            y: 0.0,
            alpha,
        };
        let (x, y) = layout.center_of(self.anchor);
        let (width, height) = layout.size(self.count());
        // Slack is negative when the layout is wider than the viewport. It is
        // zero at rest, so the grid always ends up flush with both edges.
        let slack = self.width - width;
        layout.x = (self.anchor_x - x).clamp(slack.min(0.0), slack.max(0.0));
        let lowest = (self.height - self.covered - height).min(0.0);
        layout.y = (self.anchor_y - y).clamp(lowest, 0.0);
        layout
    }

    fn level_at_rest(&self) -> Option<usize> {
        self.levels
            .iter()
            .position(|l| (l.cell / self.cell - 1.0).abs() < 1e-9)
    }

    fn scale_to(&mut self, cell: f64, pivot_y: f64) {
        self.anchor_y = pivot_y + (self.anchor_y - pivot_y) * (cell / self.cell);
        self.cell = cell;
        self.keep_anchor_in_view();
    }

    /// The two layouts of a zoom agree at the anchor and drift apart away from
    /// it, so an anchor far off screen would have them show different photos.
    fn keep_anchor_in_view(&mut self) {
        if !(0.0..=self.height).contains(&self.anchor_y) {
            self.hold(self.width / 2.0, self.height / 2.0);
        }
    }

    /// Makes the photo nearest to a point the anchor.
    fn hold(&mut self, x: f64, y: f64) {
        let layout = self.layout();
        self.anchor = layout.nearest(x, y, self.count());
        (self.anchor_x, self.anchor_y) = layout.center_of(self.anchor);
    }

    /// Applies scroll limits, then anchors to the middle of the viewport.
    fn rest(&mut self) {
        self.hold(self.width / 2.0, self.height / 2.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Camera {
        Camera::new(1_000_000, 3024.0, 1800.0, 2.0)
    }

    /// Photos of all shapes, in sections of all sizes.
    fn mixed(count: u32) -> Contents {
        let mut seed = 11u32;
        let mut random = move |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        };
        let common = [1.5, 1.5, 1.333, 1.333, 0.75, 0.667, 1.0, 0.5, 0.1, 5.0];
        let shapes = (0..count).map(|_| common[random(10) as usize]).collect();
        let mut sections = vec![0];
        while *sections.last().unwrap() < count {
            let most = if random(5) == 0 { 400 } else { 12 };
            sections.push(sections.last().unwrap() + 1 + random(most));
        }
        sections.pop();
        Contents {
            count,
            shapes,
            sections: sections.into(),
        }
    }

    fn in_style(style: Style, contents: impl Into<Contents>) -> Camera {
        let mut c = Camera::new(contents, 3024.0, 1800.0, 2.0);
        c.set_style(style);
        while c.tick(0.01) {}
        c
    }

    fn cols(layout: &Layout) -> u32 {
        match layout.plan {
            Plan::Squares { cols, .. } => cols,
            Plan::Rows(_) => panic!("not squares"),
        }
    }

    #[test]
    fn progress_goes_from_the_first_photo_to_the_last() {
        for style in [Style::Squares, Style::Rows, Style::Cards] {
            let mut c = in_style(style, mixed(400));
            assert_eq!(c.progress(), 0);
            let mut before = 0;
            for photo in 0..400 {
                c.jump_to(photo);
                assert!(c.progress() >= before, "{style:?} {photo}");
                before = c.progress();
            }
            assert_eq!(before, 399, "{style:?}");
        }
        // All of it is on screen.
        assert_eq!(in_style(Style::Squares, mixed(5)).progress(), 0);
    }

    #[test]
    fn at_rest_the_grid_fills_the_width_and_height() {
        let mut c = camera();
        for level in 0..c.levels().len() {
            c.set_level(level);
            for target in [0, 1234, 500_000, 999_999] {
                c.jump_to(target);
                let (layout, front) = c.layouts();
                assert!(front.is_none());
                assert!(layout.x.abs() < 1e-6);
                assert!((cols(&layout) as f64 * layout.cell - 3024.0).abs() < 1e-6);
                let visible = layout.visible(1800.0, c.count());
                assert!(visible.contains(&target), "{target} not in {visible:?}");
                assert!(layout.y <= 0.0);
                let bottom = layout.y + (1_000_000u32.div_ceil(cols(&layout))) as f64 * layout.cell;
                assert!(bottom >= 1800.0 - 1e-6);
            }
        }
    }

    #[test]
    fn zooming_keeps_the_photo_under_the_cursor() {
        let mut c = camera();
        c.jump_to(500_000);
        let held = c.hit(1500.0, 700.0).unwrap();
        for _ in 0..200 {
            c.zoom_by(1.01, 1500.0, 700.0);
            let (back, front) = c.layouts();
            for layout in [Some(back), front].into_iter().flatten() {
                let (_, y) = layout.center_of(held);
                assert!((y - 700.0).abs() <= layout.cell / 2.0 + 1e-6);
            }
        }
    }

    #[test]
    fn zooming_never_jumps() {
        let mut c = camera();
        c.jump_to(321_000);
        let held = c.hit(2800.0, 300.0).unwrap();
        let mut before = c.layout();
        for _ in 0..600 {
            c.zoom_by(1.003, 2800.0, 300.0);
            let after = c.layout();
            if cols(&after) == cols(&before) {
                let (a, b) = (before.center_of(held), after.center_of(held));
                assert!(
                    (a.0 - b.0).abs() < 30.0 && (a.1 - b.1).abs() < 5.0,
                    "{a:?} {b:?}"
                );
            }
            before = after;
        }
    }

    #[test]
    fn settling_ends_exactly_on_a_level() {
        let mut c = camera();
        c.zoom_by(1.3, 100.0, 100.0);
        c.end_zoom();
        let mut frames = 0;
        while c.tick(1.0 / 120.0) {
            frames += 1;
            assert!(frames < 240, "never settled");
        }
        assert!(c.layouts().1.is_none());
        assert!(!c.is_animating());
    }

    #[test]
    fn scrolling_stops_at_both_ends() {
        let mut c = camera();
        c.scroll_by(1e12);
        assert_eq!(c.layouts().0.visible(1800.0, c.count()).start, 0);
        c.scroll_by(-1e12);
        assert_eq!(c.layouts().0.visible(1800.0, c.count()).end, 1_000_000);
        c.scroll_by(50.0);
        assert!(c.layouts().0.visible(1800.0, c.count()).start < 1_000_000);
    }

    #[test]
    fn nothing_stays_below_what_covers_the_bottom() {
        for style in [Style::Squares, Style::Rows, Style::Cards] {
            let mut c = in_style(style, mixed(10_000));
            let ends = |c: &Camera| {
                let place = c.layout().slot_of(9_999);
                let caption = c.layout().caption(9_999).map_or(0.0, |c| c.height);
                place.y + place.height + caption
            };
            c.scroll_by(-1e12);
            let before = ends(&c);
            c.set_covered(100.0);
            c.scroll_by(-1e12);
            assert!((before - ends(&c) - 100.0).abs() < 1.0, "{style:?}");
            c.jump_to(5_000);
            c.reveal(9_999);
            assert!(ends(&c) <= 1700.0 + 1e-6, "{style:?}");
            assert!(c.progress() > 9_900, "{style:?}");
            c.set_covered(0.0);
            assert!(ends(&c) >= before - 1.0, "{style:?}");
        }
        // Few photos have room enough.
        let mut c = in_style(Style::Rows, mixed(3));
        let before = c.layout().y;
        c.set_covered(100.0);
        assert_eq!(c.layout().y, before);
    }

    /// Exceeding this would put two photos on screen in the same texture slot.
    #[test]
    fn most_visible_is_never_exceeded() {
        let ranges = [
            (0.0, 1e9),
            (16.8, 1e9),
            (33.6, 1e9),
            (67.2, 134.4),
            (134.4, 268.8),
            (268.8, 1e9),
        ];
        let contents = mixed(1_000_000);
        let screens = [
            (300.0, 200.0),
            (1000.0, 1700.0),
            (3024.0, 1800.0),
            (6016.0, 3384.0),
        ];
        for (width, height) in screens {
            let pivots = [(0.0, 0.0), (0.3, 0.7), (1.0, 1.0)];
            let targets = [3, 500_003, 999_990];
            let cases = pivots.into_iter().flat_map(|p| targets.map(|t| (p, t)));
            let styles = [Style::Squares, Style::Rows, Style::Cards];
            for (i, ((x, y), target)) in cases.enumerate() {
                let mut c = Camera::new(contents.clone(), width, height, 2.0);
                c.set_style(styles[i % 3]);
                c.set_level(0);
                c.jump_to(target);
                let limits = ranges.map(|(min, max)| c.most_visible(min, max));
                let mut most = [0; 6];
                for step in 0..1500 {
                    c.zoom_by(1.004, x * width, y * height);
                    if step % 50 == 0 {
                        c.scroll_by(if step % 100 == 0 { -900.0 } else { 400.0 });
                    }
                    let (back, front) = c.layouts();
                    let layouts = [Some(back), front].into_iter().flatten();
                    let runs = layouts.map(|l| l.visible(height, c.count()));
                    let (start, end) =
                        runs.fold((u32::MAX, 0), |(s, e), r| (s.min(r.start), e.max(r.end)));
                    for (i, (min, max)) in ranges.into_iter().enumerate() {
                        if (min..=max).contains(&c.cell()) {
                            most[i] = most[i].max(end - start);
                        }
                    }
                }
                for (most, limit) in most.into_iter().zip(limits) {
                    assert!(
                        most <= limit,
                        "{width}x{height}: {most} in view, limit {limit}"
                    );
                }
            }
        }
    }

    #[test]
    fn revealing_scrolls_only_when_needed() {
        let mut c = camera();
        c.jump_to(500_000);
        let before = c.layout().y;
        c.reveal(c.center());
        assert_eq!(c.layout().y, before);
        for style in [Style::Squares, Style::Rows, Style::Cards] {
            let mut c = in_style(style, mixed(1_000_000));
            for target in [499_000, 501_000, 0, 999_999] {
                c.reveal(target);
                let layout = c.layout();
                let place = layout.slot_of(target);
                let end = layout.caption(target).map_or(0.0, |c| c.height);
                assert!(place.y >= -1e-6 && place.y + place.height + end <= 1800.0 + 1e-6);
            }
        }
    }

    #[test]
    fn a_style_keeps_the_photo_in_the_middle_and_its_own_size() {
        let mut c = Camera::new(mixed(100_000), 3024.0, 1800.0, 2.0);
        c.jump_to(50_000);
        for style in [Style::Rows, Style::Cards, Style::Squares, Style::Rows] {
            let middle = c.center();
            c.set_style(style);
            let (old, new) = c.layouts();
            assert!(old.alpha == 1.0 && new.unwrap().alpha == 0.0);
            assert!(c.center().abs_diff(middle) < 6);
            let place = c.layout().slot_of(middle);
            assert!((place.y..place.y + place.height).contains(&900.0));
            c.scroll_by(-10.0);
            let (scrolled, _) = c.layouts();
            assert!((old.y - scrolled.y - 10.0).abs() < 1e-6);
            let mut frames = 0;
            while c.tick(1.0 / 120.0) {
                frames += 1;
                let (old, new) = c.layouts();
                let new = new.unwrap();
                assert!(old.alpha + new.alpha > 0.7, "{} {}", old.alpha, new.alpha);
            }
            assert!((20..40).contains(&frames));
            assert!(c.layouts().1.is_none() && c.layouts().0.alpha == 1.0);
        }
        let size = c.cell();
        c.set_level(3);
        c.set_style(Style::Squares);
        c.set_style(Style::Rows);
        assert!(c.cell() == c.levels()[3].cell && c.cell() != size);
        // At the top it stays there, with the first heading in view.
        c.jump_to(0);
        for style in [Style::Squares, Style::Rows] {
            c.set_style(style);
            assert!(c.at_top());
        }
        // Another list has nothing to fade from.
        c.relist(mixed(900), None);
        let (new, none) = c.layouts();
        assert!(new.alpha < 1.0 && none.is_none() && c.at_top());
    }

    #[test]
    fn zooming_out_of_rows_ends_in_squares() {
        let mut c = in_style(Style::Rows, mixed(200_000));
        c.jump_to(100_000);
        assert!(c.layout().is_rows());
        let held = c.hit(1500.0, 900.0).unwrap_or(c.center());
        for _ in 0..400 {
            c.zoom_by(0.99, 1500.0, 900.0);
            let (back, front) = c.layouts();
            for layout in [Some(back), front].into_iter().flatten() {
                let place = layout.slot_of(held);
                assert!((place.y - 1.0..place.y + place.height + 1.0).contains(&900.0));
            }
        }
        assert!(!c.layout().is_rows() && c.layout().heading(0).is_none());
    }

    #[test]
    fn photos_keep_their_size_when_the_window_changes() {
        // The window has no size yet when the grid is made.
        let mut c = Camera::new(1_000_000, 1.0, 1.0, 2.0);
        c.resize(3024.0, 1800.0, 2.0);
        assert!((c.cell() - 240.0).abs() < 20.0, "{}", c.cell());
        c.jump_to(500_000);
        let before = c.cell();
        for (width, height) in [(1600.0, 1200.0), (300.0, 900.0), (3024.0, 1800.0)] {
            c.resize(width, height, 2.0);
            assert!(c.layouts().1.is_none());
        }
        assert!((c.cell() - before).abs() < 1e-6);
        assert!(c.center().abs_diff(500_000) < 200);
    }

    #[test]
    fn photos_stay_put_when_others_are_added() {
        let mut c = camera();
        c.jump_to(500_000);
        c.scroll_by(-37.0);
        let before = c.layouts().0.center_of(500_000).1;
        for (count, from, to) in [
            (1_000_777, 500_000, 500_777),
            (1_000_700, 500_777, 500_700),
            (1_000_701, 500_700, 500_700),
        ] {
            c.relist(count, Some((from, to)));
            assert!((c.layouts().0.center_of(to).1 - before).abs() < 1e-6);
            assert_eq!(c.count(), count);
        }
        assert!(!c.at_top());
        // In the middle of a zoom as well.
        c.zoom_by(1.2, 900.0, 700.0);
        let held = c.hit(900.0, 700.0).unwrap();
        let before = c.layout().center_of(held).1;
        c.relist(1_000_731, Some((held, held + 30)));
        assert!((c.layout().center_of(held + 30).1 - before).abs() < 1e-6);
        c.relist(20, None);
        assert!(c.at_top() && c.layouts().0.visible(1800.0, 20) == (0..20));
        // Losing most photos leaves the rest in view.
        let mut c = camera();
        c.jump_to(999_999);
        c.relist(3, Some((999_999, 2)));
        assert_eq!(c.layouts().0.visible(1800.0, 3), 0..3);
    }

    #[test]
    fn small_and_empty_libraries_work() {
        for count in [0, 1, 5] {
            let mut c = Camera::new(count, 1000.0, 800.0, 2.0);
            c.scroll_by(-500.0);
            c.zoom_by(1.5, 10.0, 10.0);
            c.end_zoom();
            while c.tick(0.01) {}
            assert_eq!(c.layouts().0.visible(800.0, count), 0..count);
            for style in [Style::Rows, Style::Cards] {
                c.set_style(style);
                c.scroll_by(-500.0);
                c.jump_to(3);
                c.reveal(count.saturating_sub(1));
                while c.tick(0.01) {}
                let seen = c.layout().visible(800.0, count);
                assert!(seen.end == count && (seen.len() > 1 || count < 2));
                assert_eq!(c.hit(-1.0, 0.0), None);
            }
        }
    }
}
