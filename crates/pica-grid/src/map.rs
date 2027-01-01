//! Photos where they were taken.
//!
//! There's never room for all of them, so photos that are close together are shown
//! as one, with their number. Going closer has them fall apart. The world goes
//! around: whatever is in the middle, there's as much to the left as to the right.

use crate::{
    clusters::{Clusters, Place},
    land::place,
    layout::{Area, gap},
    renderer::find,
    timeline::{Depth, Placed, Way, fly, smooth},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Where photos were taken, and which of them say most.
#[derive(Clone, Default)]
pub struct Spots {
    pub photos: Arc<[u32]>,
    /// Latitude and longitude of each, or NaN if nobody knows.
    pub at: Arc<[(f32, f32)]>,
    /// The higher, the more likely a photo stands for others.
    pub worth: Arc<[u32]>,
    pub shapes: Arc<[f32]>,
}

/// How large photos are, in points, and how far apart at least.
pub const CELL: f64 = 54.0;
const APART: f64 = 66.0;
/// How large the one below the mouse gets.
const LARGE: f64 = 118.0;
/// Meters around the equator, and how many a point is when it can't get closer.
/// There are no streets on this map.
const AROUND: f64 = 40_075_017.0;
const CLOSEST: f64 = 12.0;
/// The same when it goes somewhere by itself.
const CLOSE: f64 = 60.0;
const NEAR: f64 = 250.0;
/// Room around everything, in points.
const SIDE: f64 = 70.0;
/// How long going somewhere takes, in seconds. Farther takes longer, up to a limit.
const TRIP: f64 = 0.3;
const LONGEST: f64 = 0.9;
/// How long moving on by itself takes, in seconds.
const GLIDE: f64 = 0.32;
/// How fast photos fall apart or join, in levels per second, and how fast the one
/// below the mouse grows.
const JOIN: f64 = 9.0;
const FOCUS: f64 = 0.14;

/// What's in the middle of the map, and how many pixels wide the world is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sight {
    pub at: (f64, f64),
    pub zoom: f64,
}

enum Flight {
    Path {
        from: Sight,
        to: Sight,
    },
    /// Closer to something that stays where it is on screen.
    Zoom {
        to: f64,
        x: f64,
        y: f64,
    },
}

/// Photos that are shown as one.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    place: u32,
    pub photos: u32,
    /// Which one is shown, by its number. That stays right in another list.
    photo: u32,
    /// The same by its position when the clusters were made.
    pub(crate) best: u32,
    pub area: Area,
    /// How much of it is there, from 0 to 1.
    pub alpha: f64,
    pub focused: f64,
}

/// Clusters that are being made by another thread, and for which photos.
#[derive(Default)]
struct Order {
    number: u64,
    done: Option<(Clusters, Spots)>,
}

pub struct Map {
    spots: Spots,
    clusters: Clusters,
    /// The photos that the clusters are made of, which may be from a moment ago.
    placeable: Spots,
    /// The photos have changed since clusters were last asked for.
    outdated: bool,
    order: Arc<Mutex<Order>>,
    /// How many times clusters were made.
    number: u64,
    waiting: bool,
    width: f64,
    height: f64,
    covered: f64,
    scale: f64,
    sight: Sight,
    /// All photos are in view, and that stays so when there are others.
    whole: bool,
    before: Option<Sight>,
    /// The photo to go to once it's known where everything is.
    awaited: Option<u32>,
    flight: Option<(Flight, f64, f64)>,
    /// Pixels per second.
    glide: (f64, f64),
    /// Which level of clusters is shown. It can be between two.
    level: Option<f64>,
    pointer: Option<(f64, f64)>,
    /// The best photo of what's below the mouse, by its number, and how large that
    /// and others before it are.
    focus: Option<u32>,
    grown: HashMap<u32, f64>,
    pins: Vec<Pin>,
    placed: Vec<Placed>,
}

/// How far it is from one place to another around the world, from -0.5 to 0.5.
fn across(from: f64, to: f64) -> f64 {
    let far = to - from;
    far - far.round()
}

/// The part of the world that has all of these from left to right, given their left
/// and right edges. It can go beyond the edge of the map.
fn narrowest(mut runs: Vec<(f64, f64)>) -> Option<(f64, f64)> {
    runs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (first, mut right) = *runs.first()?;
    // What's left when the widest gap is left out.
    let mut widest = (0.0, first);
    for (left, end) in &runs[1..] {
        if left - right > widest.0 {
            widest = (left - right, *left);
        }
        right = right.max(*end);
    }
    let last = first + 1.0 - right;
    Some(match widest.0 > last {
        true => (widest.1, widest.1 + 1.0 - widest.0),
        false => (first, right),
    })
}

impl Map {
    pub fn new() -> Self {
        Self {
            spots: Spots::default(),
            clusters: Clusters::default(),
            placeable: Spots::default(),
            outdated: false,
            order: Arc::default(),
            number: 0,
            waiting: false,
            width: 1.0,
            height: 1.0,
            covered: 0.0,
            scale: 1.0,
            sight: Sight {
                at: (0.5, 0.4),
                zoom: 1.0,
            },
            whole: true,
            before: None,
            awaited: None,
            flight: None,
            glide: (0.0, 0.0),
            level: None,
            pointer: None,
            focus: None,
            grown: HashMap::new(),
            pins: Vec::new(),
            placed: Vec::new(),
        }
    }

    fn points(&self, points: f64) -> f64 {
        points * self.scale
    }

    pub fn resize(&mut self, width: f64, height: f64, scale: f64) {
        // As close as before, and the same in the middle.
        self.sight.zoom *= scale / self.scale;
        (self.width, self.height, self.scale) = (width, height, scale);
        self.level = None;
        match self.whole {
            true => self.sight = self.everything(),
            false => self.keep_in_view(),
        }
    }

    pub fn set_covered(&mut self, covered: f64) {
        self.covered = covered;
    }

    /// Shows other photos. What's in view stays, unless none of them are there.
    pub fn relist(&mut self, spots: Spots) {
        let same = Arc::ptr_eq(&self.spots.photos, &spots.photos);
        let same = same && Arc::ptr_eq(&self.spots.worth, &spots.worth);
        self.spots = spots;
        self.outdated |= !same;
    }

    /// Has another thread find out which photos are close together.
    fn order_clusters(&mut self) {
        self.outdated = false;
        self.number += 1;
        self.waiting = true;
        let (spots, order, number) = (self.spots.clone(), self.order.clone(), self.number);
        let (closest, furthest) = (APART * CLOSEST / AROUND, APART / 400.0);
        rayon::spawn(move || {
            if order.lock().unwrap().number > number {
                return;
            }
            let on_map = |at: &(f32, f32)| match at.0.is_nan() {
                true => *at,
                false => {
                    let (x, y) = place(*at);
                    (x as f32, y as f32)
                }
            };
            let at: Vec<(f32, f32)> = spots.at.iter().map(on_map).collect();
            let made = Clusters::new(&at, &spots.worth, closest, furthest);
            let mut order = order.lock().unwrap();
            if number >= order.number {
                *order = Order {
                    number,
                    done: Some((made, spots)),
                };
            }
        });
    }

    fn receive_clusters(&mut self) {
        let done = {
            let mut order = self.order.lock().unwrap();
            let is_last = order.number == self.number;
            order.done.take().filter(|_| is_last)
        };
        let Some((clusters, placeable)) = done else {
            return;
        };
        (self.clusters, self.placeable) = (clusters, placeable);
        (self.waiting, self.level) = (false, None);
        let awaited = self.awaited.take();
        if let Some(position) = awaited.and_then(|photo| find(&self.spots.photos, photo)) {
            self.go_to(position);
            self.land();
        } else if self.whole {
            self.sight = self.everything();
        } else {
            let mut seen = false;
            let (width, height) = (self.width, self.height);
            let level = self.clusters.level_for(self.apart());
            let near = |place: &Place| self.may_be_seen(place);
            self.clusters.visit(level, near, |number| {
                let (x, y) = self.on_screen(self.clusters.place(number).at);
                seen |= (0.0..width).contains(&x) && (0.0..height).contains(&y);
            });
            if !seen && self.clusters.count() > 0 {
                self.sight = self.everything();
                self.whole = true;
            }
        }
    }

    /// Whether nobody knows yet where the photos go.
    pub fn is_waiting(&self) -> bool {
        self.waiting || self.outdated
    }

    /// How many photos there are, and how many of them are somewhere.
    pub fn count(&self) -> (u32, u32) {
        (self.spots.photos.len() as u32, self.clusters.count())
    }

    /// The least and the most the world can be wide.
    fn limits(&self) -> (f64, f64) {
        // There's never less than all of the world in view, and never more.
        let least = self.width.max(self.height);
        (least, (AROUND / CLOSEST * self.scale).max(least))
    }

    /// How far apart photos have to be on the map.
    fn apart(&self) -> f64 {
        self.points(APART) / self.sight.zoom
    }

    pub fn sight(&self) -> Sight {
        self.sight
    }

    pub fn is_whole(&self) -> bool {
        self.whole
    }

    fn keep_in_view(&mut self) {
        let (least, most) = self.limits();
        let sight = &mut self.sight;
        sight.zoom = sight.zoom.clamp(least, most);
        sight.at.0 -= sight.at.0.floor();
        let half = self.height / 2.0 / sight.zoom;
        sight.at.1 = sight.at.1.clamp(half, (1.0 - half).max(half));
    }

    /// The view that has all photos in it.
    fn everything(&self) -> Sight {
        let zoom = self.limits().0;
        let runs = self.clusters.edges();
        let bounds = narrowest(runs).zip(self.clusters.bounds());
        let Some(((left, right), [_, top, _, bottom])) = bounds else {
            let middle = (0.5, (self.height / 2.0 / zoom).max(0.42));
            return self.valid(Sight { at: middle, zoom });
        };
        self.around(left, top as f64, right, bottom as f64, CLOSE)
    }

    /// The view that has a part of the world in it, as close as it gets but at least
    /// so many meters to a point.
    fn around(&self, left: f64, top: f64, right: f64, bottom: f64, meters: f64) -> Sight {
        let side = self
            .points(SIDE)
            .min(self.width / 4.0)
            .min(self.height / 4.0);
        let height = self.height - self.covered;
        let across = (self.width - 2.0 * side) / (right - left).max(1e-9);
        let down = (height - 2.0 * side) / (bottom - top).max(1e-9);
        let most = AROUND / meters * self.scale;
        let zoom = across.min(down).min(most).max(self.limits().0);
        let lower = self.covered / 2.0 / zoom;
        self.valid(Sight {
            at: ((left + right) / 2.0, (top + bottom) / 2.0 + lower),
            zoom,
        })
    }

    fn valid(&self, sight: Sight) -> Sight {
        let (least, most) = self.limits();
        let zoom = sight.zoom.clamp(least, most);
        let half = self.height / 2.0 / zoom;
        Sight {
            at: (
                sight.at.0 - sight.at.0.floor(),
                sight.at.1.clamp(half, (1.0 - half).max(half)),
            ),
            zoom,
        }
    }

    /// Where a latitude and longitude are on screen.
    pub fn find(&self, at: (f32, f32)) -> (f64, f64) {
        let (x, y) = place(at);
        self.on_screen((x as f32, y as f32))
    }

    /// Where a place on the map is on screen.
    pub(crate) fn on_screen(&self, at: (f32, f32)) -> (f64, f64) {
        let Sight { at: middle, zoom } = self.sight;
        (
            across(middle.0, at.0 as f64) * zoom + self.width / 2.0,
            (at.1 as f64 - middle.1) * zoom + self.height / 2.0,
        )
    }

    /// Whether some of a place could be in view.
    fn may_be_seen(&self, place: &Place) -> bool {
        let [left, top, right, bottom] = place.bounds.map(|v| v as f64);
        let margin = 2.0 * self.apart();
        let (half_x, half_y) = (
            self.width / 2.0 / self.sight.zoom + margin,
            self.height / 2.0 / self.sight.zoom + margin,
        );
        let middle = across(self.sight.at.0, (left + right) / 2.0).abs();
        let inside = middle <= half_x + (right - left) / 2.0;
        let (above, below) = (self.sight.at.1 - half_y, self.sight.at.1 + half_y);
        inside && bottom >= above && top <= below
    }

    fn moved(&mut self) {
        self.whole = false;
        self.before = None;
        self.flight = None;
    }

    /// Moves it by so many pixels.
    pub fn pan(&mut self, x: f64, y: f64) {
        self.moved();
        self.glide = (0.0, 0.0);
        self.push(x, y);
    }

    fn push(&mut self, x: f64, y: f64) {
        self.sight.at.0 -= x / self.sight.zoom;
        self.sight.at.1 -= y / self.sight.zoom;
        self.keep_in_view();
    }

    /// Has it move on by itself, in pixels per second.
    pub fn glide(&mut self, x: f64, y: f64) {
        self.glide = (x, y);
    }

    /// Goes closer, or further away, around a point on screen.
    pub fn zoom_by(&mut self, factor: f64, x: f64, y: f64) {
        let (x, y) = self.aim(factor, x, y);
        self.moved();
        self.glide = (0.0, 0.0);
        self.zoom_around(self.sight.zoom * factor, x, y);
    }

    /// What to go closer to. A photo is much larger than the place it stands for, and
    /// whoever points at it doesn't want to see what's below its corner.
    fn aim(&self, factor: f64, x: f64, y: f64) -> (f64, f64) {
        let pin = self.hit(x, y).filter(|_| factor > 1.0);
        pin.map_or((x, y), |pin| {
            self.on_screen(self.clusters.place(pin.place).at)
        })
    }

    fn zoom_around(&mut self, zoom: f64, x: f64, y: f64) {
        let (least, most) = self.limits();
        let zoom = zoom.clamp(least, most);
        let (x, y) = (x - self.width / 2.0, y - self.height / 2.0);
        let gain = 1.0 / self.sight.zoom - 1.0 / zoom;
        self.sight.at.0 += x * gain;
        self.sight.at.1 += y * gain;
        self.sight.zoom = zoom;
        self.keep_in_view();
    }

    /// The same, but takes a moment.
    pub fn zoom_to(&mut self, factor: f64, x: f64, y: f64) {
        let from = match &self.flight {
            Some((Flight::Zoom { to, .. }, ..)) => *to,
            _ => self.sight.zoom,
        };
        let (least, most) = self.limits();
        let to = (from * factor).clamp(least, most);
        let (x, y) = self.aim(factor, x, y);
        self.moved();
        self.flight = Some((Flight::Zoom { to, x, y }, 0.0, TRIP));
    }

    /// Goes closer to a photo that's in view, and has it move to the middle.
    pub fn zoom_on(&mut self, factor: f64, position: u32) {
        let from = match &self.flight {
            Some((Flight::Path { to, .. }, ..)) => to.zoom,
            _ => self.sight.zoom,
        };
        let Some(at) = self.spot(position) else {
            return;
        };
        self.moved();
        self.fly_to(self.valid(Sight {
            at,
            zoom: from * factor,
        }));
    }

    fn fly_to(&mut self, to: Sight) {
        let from = self.sight;
        let far = across(from.at.0, to.at.0).hypot(to.at.1 - from.at.1);
        let (_, length) = fly((0.0, from.zoom), (far, to.zoom), self.width, 0.0);
        let seconds = (TRIP * 0.6 + length * 0.12).clamp(TRIP, LONGEST);
        self.glide = (0.0, 0.0);
        self.flight = Some((Flight::Path { from, to }, 0.0, seconds));
    }

    /// Shows all photos, or what was there before.
    pub fn show_whole(&mut self) {
        match self.before.take().filter(|_| self.whole) {
            Some(before) => {
                self.whole = false;
                self.fly_to(before);
            }
            None => {
                let before = self.sight;
                self.fly_to(self.everything());
                (self.whole, self.before) = (true, Some(before));
            }
        }
    }

    /// Goes to a photo, and close enough to see where that is.
    pub fn go_to(&mut self, position: u32) {
        if self.is_waiting() {
            self.awaited = self.spots.photos.get(position as usize).copied();
            return;
        }
        let Some(at) = self.spot(position) else {
            return;
        };
        let close = AROUND / NEAR * self.scale;
        self.moved();
        let to = Sight {
            at,
            zoom: self.sight.zoom.max(close),
        };
        self.fly_to(self.valid(to));
    }

    /// Moves just far enough to show a photo, or goes there if it's far away.
    pub fn reveal(&mut self, position: u32) {
        let Some(at) = self.spot(position) else {
            return;
        };
        let (x, y) = self.on_screen((at.0 as f32, at.1 as f32));
        let side = self.points(CELL);
        let clamp = |v: f64, end: f64| v.clamp(side, (end - side).max(side));
        let to = (clamp(x, self.width), clamp(y, self.height - self.covered));
        let (dx, dy) = (to.0 - x, to.1 - y);
        if dx.abs() > self.width || dy.abs() > self.height {
            self.go_to(position);
        } else if dx != 0.0 || dy != 0.0 {
            let zoom = self.sight.zoom;
            let at = self.sight.at;
            self.moved();
            self.fly_to(self.valid(Sight {
                at: (at.0 - dx / zoom, at.1 - dy / zoom),
                zoom,
            }));
        }
    }

    /// Where a photo was taken, on the map.
    fn spot(&self, position: u32) -> Option<(f64, f64)> {
        let at = *self.spots.at.get(position as usize)?;
        (!at.0.is_nan()).then(|| place(at))
    }

    /// Ends all movement.
    pub fn land(&mut self) {
        if let Some((flight, ..)) = self.flight.take() {
            self.go_along(&flight, 1.0, 1.0);
        }
        (self.glide, self.level) = ((0.0, 0.0), None);
        self.grown.clear();
    }

    /// `step` is how much of what's left is done with this frame.
    fn go_along(&mut self, flight: &Flight, part: f64, step: f64) {
        match *flight {
            Flight::Path { to, .. } if part >= 1.0 => self.sight = to,
            Flight::Path { from, to } => {
                let (dx, dy) = (across(from.at.0, to.at.0), to.at.1 - from.at.1);
                let far = dx.hypot(dy);
                let way = match far > 0.0 {
                    true => (dx / far, dy / far),
                    false => (0.0, 0.0),
                };
                let ((gone, zoom), _) = fly((0.0, from.zoom), (far, to.zoom), self.width, part);
                // Not further away than there's a world.
                self.sight = self.valid(Sight {
                    at: (from.at.0 + way.0 * gone, from.at.1 + way.1 * gone),
                    zoom,
                });
            }
            Flight::Zoom { to, x, y } => {
                let zoom = self.sight.zoom * (to / self.sight.zoom).powf(step);
                self.zoom_around(zoom, x, y);
            }
        }
    }

    pub fn point(&mut self, at: Option<(f64, f64)>) {
        self.pointer = at;
        self.find_focus();
    }

    fn find_focus(&mut self) {
        let pin = self.pointer.and_then(|(x, y)| self.hit(x, y));
        self.focus = pin.map(|pin| pin.photo);
    }

    /// Moves everything on. Returns whether there's more to come.
    pub fn tick(&mut self, seconds: f64) -> bool {
        if self.outdated {
            self.order_clusters();
        }
        // Once they're here, it takes another frame to see what's below the mouse.
        let mut moving = self.waiting;
        if self.waiting {
            self.receive_clusters();
        }
        if let Some((flight, before, all)) = self.flight.take() {
            let done = (before + seconds / all).min(1.0);
            let (last, now) = (smooth(before), smooth(done));
            let step = (now - last) / (1.0 - last).max(1e-9);
            self.go_along(&flight, now, step);
            if done < 1.0 {
                self.flight = Some((flight, done, all));
            }
            moving = true;
        }
        if self.glide != (0.0, 0.0) {
            let (x, y) = self.glide;
            self.push(x * seconds, y * seconds);
            let slower = (-seconds / GLIDE).exp();
            self.glide = (x * slower, y * slower);
            if self.glide.0.hypot(self.glide.1) < self.points(12.0) {
                self.glide = (0.0, 0.0);
            }
            moving = true;
        }
        let to = self.clusters.level_for(self.apart()) as f64;
        // Never so far behind that there would be too many.
        let level = self.level.unwrap_or(to).max(to - 1.0);
        // Those that are far behind go faster.
        let step = seconds * JOIN * (1.0 + (to - level).abs());
        let level = level + (to - level).clamp(-step, step);
        self.level = Some(level);
        moving |= level != to;

        self.find_focus();
        let (focus, step) = (self.focus, seconds / FOCUS);
        if let Some(photo) = focus {
            self.grown.entry(photo).or_insert(0.0);
        }
        self.grown.retain(|photo, grown| {
            let is_focus = Some(*photo) == focus;
            let before = *grown;
            *grown = match is_focus {
                true => (before + step).min(1.0),
                false => before - step,
            };
            moving |= *grown != before && *grown > 0.0;
            *grown > 0.0
        });
        self.place_photos(level);
        moving
    }

    /// Finds out what goes where.
    fn place_photos(&mut self, level: f64) {
        self.pins.clear();
        self.placed.clear();
        // While they fall apart or join, they're on the way between two levels.
        let (finer, part) = (level.floor() as usize, smooth(level.fract()));
        let mut found = std::mem::take(&mut self.pins);
        let cell = self.points(CELL);
        let clusters = &self.clusters;
        let near = |place: &Place| self.may_be_seen(place);
        clusters.visit(finer, near, |number| {
            let own = clusters.place(number);
            let (mut x, mut y) = self.on_screen(own.at);
            let (mut alpha, mut photos) = (1.0, own.photos);
            if part > 0.0 {
                let within = clusters.place(clusters.at_next(number, finer));
                let to = self.on_screen(within.at);
                // Around the world, the way there isn't across all of it.
                let far = across(own.at.0 as f64, within.at.0 as f64) * self.sight.zoom;
                (x, y) = (x + far * part, y + (to.1 - y) * part);
                if within.best != own.best {
                    alpha = (1.0 - part * part).max(0.0);
                } else if part > 0.5 {
                    photos = within.photos;
                }
            }
            let photo = self.placeable.photos[own.best as usize];
            let focused = self.grown.get(&photo).copied().map_or(0.0, smooth);
            let size = cell + (self.points(LARGE) - cell) * focused;
            let area = Area {
                x: x - size / 2.0,
                y: y - size / 2.0,
                width: size,
                height: size,
            };
            let (right, bottom) = (area.x + size, area.y + size);
            if right > 0.0 && area.x < self.width && bottom > 0.0 && area.y < self.height {
                found.push(Pin {
                    place: number,
                    photos,
                    photo,
                    best: own.best,
                    area,
                    alpha,
                    focused,
                });
            }
        });
        // Those that leave are below the others, and what's below the mouse is on top.
        found.sort_by(|a, b| {
            let key = |pin: &Pin| (pin.focused > 0.0, pin.focused, pin.alpha);
            key(a).partial_cmp(&key(b)).expect("neither is NaN")
        });
        let gap = gap(cell);
        let placed = found.iter().map(|pin| Placed {
            photo: pin.photo,
            position: pin.best,
            area: Area {
                width: pin.area.width + gap,
                height: pin.area.height + gap,
                ..pin.area
            },
            shape: (self.placeable.shapes.get(pin.best as usize))
                .copied()
                .unwrap_or(1.0),
            alpha: pin.alpha,
            focused: pin.focused,
            depth: Depth::Pile,
        });
        self.placed.extend(placed);
        self.pins = found;
    }

    pub fn placed(&self) -> &[Placed] {
        &self.placed
    }

    /// What's in view, those in front at the end.
    pub fn pins(&self) -> &[Pin] {
        &self.pins
    }

    /// What's below the mouse, once it has grown a bit.
    pub fn focus(&self) -> Option<&Pin> {
        self.pins.last().filter(|pin| pin.focused > 0.0)
    }

    pub fn is_focusing(&self) -> bool {
        !self.grown.is_empty()
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<&Pin> {
        let mut pins = self.pins.iter().rev();
        pins.find(|pin| pin.alpha > 0.5 && pin.area.contains(x, y))
    }

    /// The photos that something on the map stands for, by their numbers.
    pub fn photos_of(&self, pin: &Pin) -> Vec<u32> {
        let photos = self.positions_of(pin).iter();
        photos
            .map(|at| self.placeable.photos[*at as usize])
            .collect()
    }

    /// The same by their positions. They are from before while it's waiting.
    pub fn positions_of(&self, pin: &Pin) -> &[u32] {
        self.clusters.photos(pin.place)
    }

    /// Where the photo that's shown is in the list. It may have left just now.
    pub fn position_of(&self, pin: &Pin) -> Option<u32> {
        match self.is_waiting() {
            true => find(&self.spots.photos, pin.photo),
            false => Some(pin.best),
        }
    }

    /// What stands for a photo in view.
    pub fn pin_of(&self, position: u32) -> Option<&Pin> {
        let position = match self.is_waiting() {
            true => {
                let photo = *self.spots.photos.get(position as usize)?;
                find(&self.placeable.photos, photo)?
            }
            false => position,
        };
        let own = |pin: &&Pin| pin.best == position;
        self.pins.iter().rev().find(own).or_else(|| {
            let level = self.level?.round() as usize;
            let place = self.clusters.place_with(position, level)?;
            self.pins.iter().find(|pin| pin.place == place)
        })
    }

    pub fn place_of(&self, position: u32) -> Area {
        let middle = Area {
            x: self.width / 2.0,
            y: self.height / 2.0,
            width: 1.0,
            height: 1.0,
        };
        self.pin_of(position).map_or(middle, |pin| pin.area)
    }

    /// What's closest to the middle.
    pub fn center(&self) -> u32 {
        let (x, y) = (self.width / 2.0, self.height / 2.0);
        let far = |pin: &&Pin| {
            let (px, py) = pin.area.middle();
            (px - x).hypot(py - y)
        };
        let nearest = self.pins.iter().min_by(|a, b| far(a).total_cmp(&far(b)));
        nearest.and_then(|pin| self.position_of(pin)).unwrap_or(0)
    }

    /// What's next to something in one direction. Itself if there's nothing.
    pub fn beside(&self, position: u32, way: Way) -> u32 {
        let Some(from) = self.pin_of(position) else {
            return self.center();
        };
        let (x, y) = from.area.middle();
        let far = |pin: &&Pin| {
            let (px, py) = pin.area.middle();
            let (dx, dy) = (px - x, py - y);
            let (along, aside) = match way {
                Way::Back => (-dx, dy),
                Way::On => (dx, dy),
                Way::Up => (-dy, dx),
                Way::Down => (dy, dx),
            };
            // Off to the side is worse than further away.
            (along > 1.0 && along >= aside.abs() * 0.5).then_some(along + 2.0 * aside.abs())
        };
        let all = self.pins.iter().filter(|pin| pin.alpha > 0.5);
        let next = all.filter_map(|pin| Some((far(&pin)?, pin)));
        let next = next.min_by(|a, b| a.0.total_cmp(&b.0));
        let next = next.map_or(from, |(_, pin)| pin);
        self.position_of(next).unwrap_or(position)
    }

    /// Goes on by a part of the screen.
    pub fn turn(&mut self, part: f64) {
        let sight = Sight {
            at: (
                self.sight.at.0,
                self.sight.at.1 + part * self.height * 0.8 / self.sight.zoom,
            ),
            ..self.sight
        };
        self.moved();
        self.fly_to(self.valid(sight));
    }
}

impl Default for Map {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const PARIS: (f32, f32) = (48.8566, 2.3522);
    const LYON: (f32, f32) = (45.764, 4.8357);
    const TOKYO: (f32, f32) = (35.6762, 139.6503);
    const FIJI: (f32, f32) = (-17.7134, 178.065);
    const SAMOA: (f32, f32) = (-13.759, -172.1046);

    fn map(at: &[(f32, f32)]) -> Map {
        let mut map = Map::new();
        map.resize(2400.0, 1500.0, 2.0);
        map.relist(Spots {
            photos: (0..at.len() as u32).map(|i| 100 + i).collect(),
            at: at.into(),
            worth: (0..at.len() as u32).collect(),
            shapes: Arc::default(),
        });
        rest(&mut map);
        map
    }

    /// Waits until nothing moves any more. Returns how many frames that took.
    fn rest(map: &mut Map) -> usize {
        let started = Instant::now();
        for frame in 1.. {
            if !map.tick(1.0 / 120.0) {
                return frame;
            }
            assert!(started.elapsed() < Duration::from_secs(10));
            if map.is_waiting() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        unreachable!()
    }

    /// How many photos each thing in view stands for, from left to right.
    fn seen(map: &Map) -> Vec<u32> {
        let mut pins: Vec<&Pin> = map.pins().iter().collect();
        pins.sort_by(|a, b| a.area.x.total_cmp(&b.area.x));
        pins.iter().map(|pin| pin.photos).collect()
    }

    #[test]
    fn photos_fall_apart_and_join_again() {
        let mut spots = vec![PARIS; 5];
        spots.extend([LYON, LYON, TOKYO, (f32::NAN, f32::NAN)]);
        let mut map = map(&spots);
        assert_eq!(map.count(), (9, 8));
        assert_eq!(seen(&map), [7, 1]);
        assert!(map.is_whole());
        let (x, y) = map
            .pins()
            .iter()
            .find(|p| p.photos == 7)
            .unwrap()
            .area
            .middle();
        // The one that says most is shown.
        assert_eq!(map.hit(x, y).unwrap().best, 6);
        assert_eq!(map.photos_of(map.hit(x, y).unwrap()).len(), 7);
        map.zoom_to(8.0, x, y);
        assert!(rest(&mut map) > 20);
        assert_eq!(seen(&map), [5, 2]);
        assert!(!map.is_whole());
        // They're further apart than they're large.
        let pins = map.pins();
        let far = (pins[0].area.x - pins[1].area.x).hypot(pins[0].area.y - pins[1].area.y);
        assert!(far > pins[0].area.width);
        map.zoom_to(1.0 / 8.0, x, y);
        rest(&mut map);
        assert_eq!(seen(&map), [7, 1]);
        // Back to what was there.
        map.go_to(7);
        rest(&mut map);
        assert_eq!(seen(&map), [1]);
        let close = map.sight();
        map.show_whole();
        rest(&mut map);
        assert_eq!(seen(&map), [7, 1]);
        map.show_whole();
        rest(&mut map);
        assert_eq!(seen(&map), [1]);
        assert!((map.sight().zoom / close.zoom - 1.0).abs() < 1e-9);
    }

    #[test]
    fn everything_fits_even_across_the_edge_of_the_map() {
        let map = map(&[FIJI, SAMOA]);
        assert_eq!(seen(&map), [1, 1]);
        let mut pins: Vec<&Pin> = map.pins().iter().collect();
        pins.sort_by(|a, b| a.area.x.total_cmp(&b.area.x));
        // Samoa is to the right, and they're not a world apart.
        assert_eq!((pins[0].best, pins[1].best), (0, 1));
        let far = pins[1].area.x - pins[0].area.x;
        assert!((1500.0..2300.0).contains(&far), "{far}");
        assert_eq!(map.beside(0, Way::On), 1);
        assert_eq!(map.beside(1, Way::Back), 0);
        assert_eq!(map.beside(1, Way::On), 1);
        assert_eq!(narrowest(vec![(0.2, 0.3), (0.25, 0.5)]), Some((0.2, 0.5)));
        let (left, right) = narrowest(vec![(0.9, 0.95), (0.05, 0.1)]).unwrap();
        assert!((left - 0.9).abs() < 1e-9 && (right - 1.1).abs() < 1e-9);
    }

    #[test]
    fn what_is_below_the_mouse_stays_there() {
        let mut map = map(&[PARIS, LYON, TOKYO]);
        let below = |map: &Map, x: f64, y: f64| {
            let Sight { at, zoom } = map.sight();
            let x = at.0 + (x - 1200.0) / zoom;
            (x - x.floor(), at.1 + (y - 750.0) / zoom)
        };
        map.zoom_by(3.0, 1200.0, 750.0);
        let before = below(&map, 500.0, 900.0);
        map.zoom_by(1.7, 500.0, 900.0);
        map.zoom_to(2.0, 500.0, 900.0);
        rest(&mut map);
        let after = below(&map, 500.0, 900.0);
        assert!((before.0 - after.0).abs() < 1e-9 && (before.1 - after.1).abs() < 1e-9);
        map.pan(-300.0, 40.0);
        let moved = below(&map, 200.0, 940.0);
        assert!((moved.0 - after.0).abs() < 1e-9 && (moved.1 - after.1).abs() < 1e-9);
        // It never leaves the world, however far one goes.
        map.pan(1e9, 1e9);
        map.zoom_by(1e-9, 0.0, 0.0);
        assert_eq!(map.sight().zoom, 2400.0);
        map.zoom_by(1e12, 0.0, 0.0);
        let Sight { at, zoom } = map.sight();
        assert!((0.0..1.0).contains(&at.0) && (0.0..1.0).contains(&at.1));
        assert!((zoom - AROUND / CLOSEST * 2.0).abs() < 1.0);
    }

    #[test]
    fn the_photo_below_the_mouse_gets_larger() {
        let mut map = map(&[PARIS, TOKYO]);
        let area = map.place_of(0);
        map.point(Some(area.middle()));
        rest(&mut map);
        let focus = map.focus().unwrap();
        assert_eq!((focus.best, focus.focused), (0, 1.0));
        assert_eq!(focus.area.width, LARGE * 2.0);
        assert_eq!(focus.area.middle(), area.middle());
        map.point(None);
        rest(&mut map);
        assert!(map.focus().is_none() && !map.is_focusing());
        assert_eq!(map.place_of(0), area);
    }

    #[test]
    fn the_photo_below_the_mouse_stays_large_in_another_list() {
        let mut map = map(&[TOKYO, FIJI, PARIS]);
        // It's not about all of them any more, so nothing moves.
        map.pan(1.0, 0.0);
        rest(&mut map);
        map.point(Some(map.place_of(2).middle()));
        rest(&mut map);
        let large = |map: &Map| {
            let large = map.pins().iter().filter(|pin| pin.focused > 0.0);
            let photos = large.map(|pin| (map.photos_of(pin), pin.focused));
            photos.collect::<Vec<_>>()
        };
        assert_eq!(large(&map), [(vec![102], 1.0)]);
        let list = |all: &[(u32, (f32, f32))]| Spots {
            photos: all.iter().map(|one| one.0).collect(),
            at: all.iter().map(|one| one.1).collect(),
            ..Spots::default()
        };
        let (tokyo, fiji, paris) = ((100, TOKYO), (101, FIJI), (102, PARIS));
        // First there's nothing at its old position, and later another photo.
        for all in [&[paris][..], &[tokyo, fiji, paris], &[paris, fiji, tokyo]] {
            map.relist(list(all));
            let started = Instant::now();
            while map.tick(1.0 / 120.0) {
                assert_eq!(large(&map), [(vec![102], 1.0)]);
                assert!(started.elapsed() < Duration::from_secs(10));
            }
            assert_eq!(large(&map), [(vec![102], 1.0)]);
        }
        // Without it, the one that's there instead grows.
        map.relist(list(&[tokyo, (103, PARIS)]));
        rest(&mut map);
        assert_eq!(large(&map), [(vec![103], 1.0)]);
        // And when nothing is there, nothing is large.
        map.relist(list(&[tokyo]));
        rest(&mut map);
        assert_eq!((large(&map), map.is_focusing()), (vec![], false));
    }

    #[test]
    fn another_list_keeps_the_place() {
        let mut map = map(&[PARIS, LYON, TOKYO]);
        map.go_to(0);
        rest(&mut map);
        let before = map.sight();
        let list = |at: &[(f32, f32)]| Spots {
            photos: (0..at.len() as u32).collect(),
            at: at.into(),
            ..Spots::default()
        };
        map.relist(list(&[PARIS, PARIS]));
        rest(&mut map);
        assert_eq!((map.sight(), seen(&map)), (before, vec![2]));
        // Nothing of this one is there.
        map.relist(list(&[TOKYO]));
        rest(&mut map);
        assert_eq!(seen(&map), [1]);
        assert_ne!(map.sight(), before);
        map.relist(list(&[(f32::NAN, f32::NAN)]));
        rest(&mut map);
        assert_eq!((seen(&map), map.count()), (vec![], (1, 0)));
    }
}
