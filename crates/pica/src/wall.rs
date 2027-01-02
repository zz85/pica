//! All photos of a slideshow on one wall, and a camera that goes over it from one photo
//! to the next. It can also stand back and see many of them at once.
//!
//! On a high wall, rows go to the right and to the left in turns, so that the next photo is
//! always beside the one that's up. A long one has three rows, and somebody flies along it.

use crate::space::{EYE, SHINE};
use pica_edit::{Place, Tilt};
use pica_grid::{
    Area,
    rows::{NARROWEST, Rows, WIDEST},
};
use std::{f64::consts::PI, sync::Arc};

/// How high rows should be. Everything on the wall is measured like this.
const ROW: f64 = 300.0;
/// How many of them are seen from afar.
const FAR: f64 = 5.0;
/// What to take for a photo's shape until somebody knows it.
const USUAL: f32 = 1.5;
/// How much closer the camera comes while a photo is up, and by how much it turns.
const CLOSER: f64 = 0.07;
const TURNS: f64 = 0.045;
/// How far it looks ahead on its way, in radians: to the sides, and up and down.
const AHEAD: (f64, f64) = (0.46, 0.34);
/// How far around it goes with the mouse.
const AROUND: (f64, f64) = (0.4, 0.3);
/// The light on photos around the one that's up, and on those seen from afar.
const DIM: f64 = 0.05;
const LIT: f64 = 0.72;
/// How much larger a photo gets that the mouse is on.
const RISES: f64 = 0.07;
/// How quickly things follow the user, each second.
const FOLLOWS: f64 = 7.0;
/// From further away than this many times what's seen from afar, nobody could follow.
const TOO_FAR: f64 = 2.5;

/// How many rows a long wall has, and the space between photos there.
const LANES: usize = 3;
const GAP: f64 = 9.0;
/// How much of the screen's height it is from afar, and how far above the middle. Below it,
/// there's the floor.
const TALL: f64 = 0.72;
const ABOVE: f64 = 0.04;
/// The light on its photos from afar.
const BRIGHT: f64 = 0.86;
/// How far it swings around at most while somebody flies along it, in radians, and how far
/// with the mouse.
const SWINGS: f64 = 0.66;
const SWAYS: (f64, f64) = (0.16, 0.1);
/// How much that is for a screen each second, and how much further away it is then.
const FAST: f64 = 0.55;
const AWAY: f64 = 0.14;
/// How quickly a flight follows the user, and the wall the flight, each second.
const FLIES: f64 = 11.0;
const ARRIVES: f64 = 3.5;
/// How far it comes from when it arrives, and how far somebody flies at most, in screens.
/// From further away it begins nearer, as all of that would only be a blur.
const COMES: f64 = 1.1;
const LEAPS: f64 = 6.0;
const TURNS_TO: f64 = 7.0;
/// For how long it goes on by itself once somebody lets go, in seconds.
const ROLLS: f64 = 0.35;

/// How photos hang on a wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// In rows that are as wide as what's seen from afar. With more photos, it's higher.
    High,
    /// In three rows, which are longer with more photos. It stands on a shiny floor.
    Long,
}

impl Kind {
    /// The most photos on a wall. On a high one, that's what somebody sees in half a day.
    /// Along a long one, they can get anywhere, and hanging these takes a few milliseconds.
    pub fn most(self) -> usize {
        match self {
            Self::High => 10_000,
            Self::Long => 100_000,
        }
    }
}

/// Where photos are.
#[derive(Debug)]
pub struct Plan {
    /// Where the first of them is in the list.
    first: usize,
    count: usize,
    photos: Photos,
    width: f64,
    height: f64,
    /// How wide the screen is for its height.
    screen: f64,
}

#[derive(Debug)]
enum Photos {
    High(Rows),
    Long(Lanes),
}

/// Rows that are as high as each other, and go on for as long as there are photos.
#[derive(Debug)]
struct Lanes {
    areas: Vec<Area>,
    /// What's in each of them, from left to right.
    lanes: Vec<Vec<u32>>,
}

impl Lanes {
    fn new(shapes: &[f32]) -> Self {
        // Few photos would be a column.
        let count = match shapes.len() {
            0..3 => 1,
            3..6 => 2,
            _ => LANES,
        };
        let (mut lanes, mut ends) = (vec![Vec::new(); count], vec![0.0f64; count]);
        let place = |(at, shape): (usize, &f32)| {
            // Each goes where the wall is shortest. So the next one is always near.
            let lane = (0..count).min_by(|a, b| ends[*a].total_cmp(&ends[*b]));
            let lane = lane.unwrap_or(0);
            let area = Area {
                x: ends[lane],
                y: lane as f64 * (ROW + GAP),
                width: ROW * shape.clamp(NARROWEST, WIDEST) as f64,
                height: ROW,
            };
            ends[lane] += area.width + GAP;
            lanes[lane].push(at as u32);
            area
        };
        let areas = shapes.iter().enumerate().map(place).collect();
        Self { areas, lanes }
    }

    fn lane_of(&self, at: usize) -> usize {
        (self.areas[at].y / (ROW + GAP)).round() as usize
    }

    /// Where the last photo of a lane is that begins left of a place.
    fn before(&self, lane: usize, x: f64) -> usize {
        let after = self.lanes[lane].partition_point(|at| self.areas[*at as usize].x <= x);
        after.saturating_sub(1)
    }

    /// The photo at a place, or the one that's nearest to it in that lane.
    fn nearest(&self, lane: usize, x: f64) -> usize {
        self.lanes[lane][self.before(lane, x)] as usize
    }
}

impl Plan {
    /// `shapes` says how wide each photo is for its height, or 0 if nobody knows.
    pub fn new(kind: Kind, first: usize, shapes: impl Iterator<Item = f32>, screen: f64) -> Self {
        let known = |shape: f32| if shape > 0.0 { shape } else { USUAL };
        let shapes: Arc<[f32]> = shapes.map(known).collect();
        let count = shapes.len();
        let (photos, width, height) = match kind {
            Kind::High => {
                let sum: f64 = shapes.iter().map(|shape| *shape as f64).sum();
                // Few photos look like a screen together. Many are as wide as what can be seen.
                let width = ROW * (sum * screen).sqrt().min(FAR * screen);
                let rows = Rows::new(shapes, Arc::new([0]), width, ROW, 0.0);
                let (width, height) = (rows.width, rows.height);
                (Photos::High(rows), width, height)
            }
            Kind::Long => {
                let lanes = Lanes::new(&shapes);
                let ends = lanes.areas.iter().map(|area| area.x + area.width);
                let (width, high) = (ends.fold(0.0, f64::max), lanes.lanes.len() as f64);
                let height = high * (ROW + GAP) - GAP;
                (Photos::Long(lanes), width, height)
            }
        };
        Self {
            first,
            count,
            photos,
            width,
            height,
            screen,
        }
    }

    pub fn kind(&self) -> Kind {
        match self.photos {
            Photos::High(_) => Kind::High,
            Photos::Long(_) => Kind::Long,
        }
    }

    pub fn has(&self, at: usize) -> bool {
        (self.first..self.first + self.count).contains(&at)
    }

    /// Where a photo is.
    fn area(&self, at: usize) -> Area {
        let at = at.saturating_sub(self.first);
        match &self.photos {
            Photos::High(rows) => {
                let slot = rows.slot_of(at as u32);
                turned(rows, slot, rows.row_of(at as u32))
            }
            Photos::Long(lanes) => lanes.areas.get(at).copied().unwrap_or_default(),
        }
    }

    /// The photo at a place.
    fn at(&self, (x, y): (f64, f64)) -> Option<usize> {
        if self.count == 0 || y < 0.0 || y >= self.height {
            return None;
        }
        let (at, gap) = match &self.photos {
            Photos::High(rows) => {
                let own = match rows.row_at(y).is_multiple_of(2) {
                    true => x,
                    false => rows.width - x,
                };
                (rows.nearest(own, y) as usize, rows.gap())
            }
            Photos::Long(lanes) => {
                let lane = (y / (ROW + GAP)) as usize;
                (lanes.nearest(lane.min(lanes.lanes.len() - 1), x), GAP)
            }
        };
        // Nobody aims at the gaps.
        let area = self.area(self.first + at);
        let is = x >= area.x - gap && x < area.x + area.width + gap;
        is.then_some(self.first + at)
    }

    /// The one to the right or left of a photo, or above or below it.
    fn beside(&self, at: usize, (right, down): (i32, i32)) -> usize {
        let here = self.area(at);
        let rows = match &self.photos {
            Photos::High(rows) => rows,
            Photos::Long(lanes) => {
                let lane = lanes.lane_of(at - self.first);
                let next = match lane.checked_add_signed(down as isize) {
                    Some(next) if down != 0 && next < lanes.lanes.len() => {
                        lanes.nearest(next, here.middle().0)
                    }
                    Some(_) if down == 0 => {
                        let place = lanes.before(lane, here.middle().0);
                        let next = place.saturating_add_signed(right as isize);
                        lanes.lanes[lane][next.min(lanes.lanes[lane].len() - 1)] as usize
                    }
                    _ => at - self.first,
                };
                return self.first + next;
            }
        };
        let row = rows.row_of((at - self.first) as u32);
        if down != 0 {
            let y = match down > 0 {
                true => here.y + here.height + rows.gap() + 1.0,
                false => here.y - 1.0,
            };
            // The last row may not be full.
            let next = (0..40).find_map(|step| {
                let x = here.middle().0 - step as f64 / 40.0 * self.width;
                let other = here.middle().0 + step as f64 / 40.0 * self.width;
                self.at((x, y)).or_else(|| self.at((other, y)))
            });
            return next.unwrap_or(at);
        }
        let on = (right > 0) == row.is_multiple_of(2);
        let next = at.wrapping_add_signed(if on { 1 } else { -1 });
        let same = self.has(next) && rows.row_of((next - self.first) as u32) == row;
        if same { next } else { at }
    }

    /// How much of the wall is seen from afar, from left to right.
    fn far(&self) -> f64 {
        if self.kind() == Kind::Long {
            return self.height / TALL * self.screen;
        }
        let (width, height) = (self.width, self.height);
        // There's room for one that stands out at the edge.
        let all = width.max(height * self.screen) * 1.14;
        if all < 1.6 * width { all } else { width * 1.08 }.max(ROW)
    }

    /// Where the middle of the screen can be from afar: how far down on a high wall, and how
    /// far to the right on a long one. There shouldn't be much of nothing at either end.
    fn span(&self) -> (f64, f64) {
        let (room, all) = match self.kind() {
            Kind::High => (0.92 * self.far() / self.screen, self.height),
            Kind::Long => (0.86 * self.far(), self.width),
        };
        match room >= all {
            true => (all / 2.0, all / 2.0),
            false => (room / 2.0, all - room / 2.0),
        }
    }

    /// Photos that are at least partly there, and maybe some beside them.
    fn between(&self, (left, top): (f64, f64), (right, bottom): (f64, f64)) -> Vec<usize> {
        let is_there = |at: &usize| {
            let area = self.area(*at);
            area.x < right && area.x + area.width > left
        };
        match &self.photos {
            Photos::High(rows) => {
                let all = rows.between(top, bottom);
                let all = all.map(|at| self.first + at as usize);
                all.filter(is_there).collect()
            }
            Photos::Long(lanes) => {
                let of = |(lane, all): (usize, &Vec<u32>)| {
                    let from = lanes.before(lane, left).min(all.len());
                    let all = all[from..].iter().map(|at| self.first + *at as usize);
                    all.take_while(|at| self.area(*at).x < right)
                        .filter(is_there)
                        .collect::<Vec<_>>()
                };
                lanes.lanes.iter().enumerate().flat_map(of).collect()
            }
        }
    }
}

/// Every other row goes to the left. Slots have a gap at their right and bottom.
fn turned(rows: &Rows, slot: Area, row: usize) -> Area {
    let gap = rows.gap();
    let x = match row.is_multiple_of(2) {
        true => slot.x,
        false => rows.width - slot.x - slot.width,
    };
    Area {
        x,
        y: slot.y,
        width: slot.width - gap,
        height: slot.height - gap,
    }
}

/// From where the wall is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Camera {
    /// What's in the middle of the screen, and how much of the wall is as wide as that.
    x: f64,
    y: f64,
    wide: f64,
    /// How the wall is turned, in radians. At first its right side goes away, and then
    /// its bottom.
    turn: f64,
    nod: f64,
    /// How much light there is on all photos, and not only on the one that's up.
    open: f64,
}

impl Camera {
    /// One step to the right on the wall, and one down: how far that is to the right,
    /// down, and away.
    fn axes(&self) -> [[f64; 3]; 2] {
        let ((sin, cos), (dip, flat)) = (self.turn.sin_cos(), self.nod.sin_cos());
        [[cos, -sin * dip, sin * flat], [0.0, flat, dip]]
    }

    /// How far a place on the wall is from the middle of the screen: to the right, down,
    /// and behind it, in widths of the screen.
    fn to(&self, (x, y): (f64, f64)) -> [f64; 3] {
        let [right, down] = self.axes();
        let (x, y) = ((x - self.x) / self.wide, (y - self.y) / self.wide);
        [0, 1, 2].map(|i| x * right[i] + y * down[i])
    }

    /// Where that's seen on the screen.
    fn onto(&self, place: (f64, f64)) -> Option<(f64, f64)> {
        let [x, y, back] = self.to(place);
        let near = EYE / (EYE + back);
        (EYE + back > 0.1).then_some((x * near, y * near))
    }

    /// The place on the wall that's seen there.
    fn under(&self, (x, y): (f64, f64)) -> Option<(f64, f64)> {
        let [right, down] = self.axes();
        let across = x / right[0];
        let along = (y - across * right[1]) / down[1];
        let far = EYE - across * right[2] - along * down[2];
        // Otherwise, it's above the horizon.
        (far > 0.05).then(|| {
            let far = EYE / far * self.wide;
            (self.x + across * far, self.y + along * far)
        })
    }

    /// Part of the way to another one. There, it looks at the same place for as long as
    /// possible.
    fn towards(&self, to: Self, part: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * part;
        let wide = mix(self.wide.ln(), to.wide.ln()).exp();
        let (x, y) = match to.wide < self.wide {
            true => {
                let left = (1.0 - part) * wide / self.wide;
                (to.x - (to.x - self.x) * left, to.y - (to.y - self.y) * left)
            }
            false => {
                let gone = part * wide / to.wide;
                (
                    self.x + (to.x - self.x) * gone,
                    self.y + (to.y - self.y) * gone,
                )
            }
        };
        Self {
            x,
            y,
            wide,
            turn: mix(self.turn, to.turn),
            nod: mix(self.nod, to.nod),
            open: mix(self.open, to.open),
        }
    }
}

/// Where the camera goes.
#[derive(Clone, Copy, Debug)]
struct Stop {
    /// To a photo, or to where it sees many.
    to: Option<usize>,
    /// How long it has been on its way, and how long that takes.
    since: f64,
    takes: f64,
    /// How long it has been near the photo, and for how long it can.
    age: f64,
    length: f64,
    /// How much further away it is half way, as a power of e, and how it's turned there.
    lift: f64,
    turn: f64,
    nod: f64,
}

/// From 0 to 1, without a jerk at either end.
fn ease(at: f64) -> f64 {
    let at = at.clamp(0.0, 1.0);
    at * at * at * (at * (at * 6.0 - 15.0) + 10.0)
}

/// The same up to a limit, and then more and more slowly up to another one.
fn soft(value: f64, from: f64, to: f64) -> f64 {
    let (more, room) = (value.abs() - from, to - from);
    match more > 0.0 && (value > 0.0 || from > 0.0) {
        true => value.signum() * (from + room * (more / room).tanh()),
        false => value,
    }
}

impl Stop {
    fn part(&self) -> f64 {
        ease(self.since / self.takes)
    }

    /// 1 half way, and 0 at both ends.
    fn between(&self) -> f64 {
        (PI * (self.since / self.takes).clamp(0.0, 1.0))
            .sin()
            .powi(2)
    }
}

/// The wall as it's seen now.
pub struct Wall {
    pub plan: Arc<Plan>,
    /// Where the camera is, and where else it's going. It turns to a new one before it has
    /// been at the last, without a jerk.
    stops: Vec<Stop>,
    /// What's in the middle from afar, and what's to be: how far down that is on a high wall,
    /// and how far to the right on a long one.
    high: f64,
    aim: f64,
    /// How fast somebody flies along it, and how far it has swung around for that.
    speed: f64,
    swing: f64,
    /// How quickly it follows the user.
    flies: f64,
    /// Where the eye is for the mouse, each from -1 to 1, and where it's to be.
    eye: (f64, f64),
    mouse: (f64, f64),
}

impl Wall {
    /// It begins at a photo that can be up for so many seconds, or where it sees many.
    pub fn new(plan: Arc<Plan>, at: usize, near: Option<f64>) -> Self {
        let mut wall = Self {
            plan,
            stops: vec![Stop {
                to: near.map(|_| at),
                since: 1.0,
                takes: 1.0,
                age: 0.0,
                length: near.unwrap_or(1.0),
                lift: 0.0,
                turn: 0.0,
                nod: 0.0,
            }],
            high: 0.0,
            aim: 0.0,
            speed: 0.0,
            swing: 0.0,
            flies: FLIES,
            eye: (0.0, 0.0),
            mouse: (0.0, 0.0),
        };
        wall.show(at);
        wall.high = wall.aim;
        wall
    }

    /// The same, but everything is somewhere else.
    pub fn again(&self, plan: Arc<Plan>, at: usize) -> Self {
        let last = self.stops[self.stops.len() - 1];
        let stop = Stop {
            to: last.to.map(|_| at),
            since: last.takes,
            ..last
        };
        let mut wall = Self::new(plan, at, None);
        (wall.stops, wall.eye, wall.mouse) = (vec![stop], self.eye, self.mouse);
        wall
    }

    /// Whether the way to a photo is one that somebody can follow.
    pub fn reaches(&self, at: usize) -> bool {
        let (camera, to) = (self.camera(), self.plan.area(at).middle());
        let far = TOO_FAR * self.plan.far();
        let (right, down) = (to.0 - camera.x, to.1 - camera.y);
        self.plan.has(at) && right.abs().max(down.abs() * self.plan.screen) < far
    }

    /// Goes to a photo that can be up for so many seconds.
    pub fn go(&mut self, at: usize, takes: f64, length: f64) {
        self.stops.push(self.way(at, takes, length));
    }

    /// Goes to where it sees many of them, and this one.
    pub fn stand_back(&mut self, at: usize, takes: f64) {
        self.show(at);
        if self.stops.iter().all(|stop| stop.to.is_some()) {
            (self.high, self.speed, self.swing) = (self.aim, 0.0, 0.0);
        }
        self.stops.push(Stop {
            to: None,
            ..self.way(at, takes, 1.0)
        });
        let last = self.stops.len() - 1;
        let stop = &mut self.stops[last];
        (stop.lift, stop.turn, stop.nod) = (0.0, 0.0, 0.0);
    }

    fn way(&self, at: usize, takes: f64, length: f64) -> Stop {
        let mut stop = Stop {
            to: Some(at),
            since: 0.0,
            takes: takes.max(1e-3),
            age: 0.0,
            length: length.max(1e-3),
            lift: 0.0,
            turn: 0.0,
            nod: 0.0,
        };
        let (from, to) = (self.camera(), self.rest(&stop));
        let (right, down) = (to.x - from.x, to.y - from.y);
        // Both of them can be seen half way.
        let all = (from.wide + to.wide) / 2.0 + right.abs().max(down.abs() * self.plan.screen);
        let most = self.plan.far().max(to.wide);
        let half = all.max(1.8 * to.wide).min(most);
        stop.lift = (half / (from.wide * to.wide).sqrt()).ln().max(0.0);
        // From afar, it's turned already.
        let near = (1.0 - from.open).clamp(0.0, 1.0);
        let far = right.hypot(down);
        let much = near * (far / ROW).min(1.0) / far.max(1e-6);
        (stop.turn, stop.nod) = (AHEAD.0 * right * much, AHEAD.1 * down * much);
        stop
    }

    /// Has a photo in view from afar.
    pub fn show(&mut self, at: usize) {
        let (area, room) = (self.plan.area(at), self.plan.far());
        // Not right at the edge.
        let (first, last) = match self.plan.kind() {
            Kind::High => {
                let room = 0.4 * room / self.plan.screen;
                (area.y + area.height - room, area.y + room)
            }
            Kind::Long => (area.x + area.width - 0.36 * room, area.x + 0.36 * room),
        };
        self.aim = self.aim.clamp(first.min(last), last.max(first));
        self.aim = self.within(self.aim);
    }

    /// Without much of nothing at the ends of the wall.
    fn within(&self, aim: f64) -> f64 {
        let (first, last) = self.plan.span();
        aim.clamp(first, last)
    }

    /// Somebody comes along a long wall, and isn't there from one moment to the next.
    pub fn arrive(&mut self) {
        if self.plan.kind() == Kind::Long {
            self.flies = ARRIVES;
            self.high = self.aim + COMES * self.plan.far();
            self.speed = self.flies * (self.aim - self.high);
            self.swing = self.swung();
        }
    }

    /// What's in the middle of the screen, or will be.
    pub fn middle(&self) -> Option<usize> {
        let (across, down) = (self.plan.width / 2.0, self.plan.height / 2.0);
        self.plan.at(match self.plan.kind() {
            Kind::High => (across, self.aim),
            Kind::Long => (self.aim, down),
        })
    }

    /// The first photo on it, and the last.
    pub fn ends(&self) -> (usize, usize) {
        let first = self.plan.first;
        (first, first + self.plan.count.saturating_sub(1))
    }

    /// Goes up or down from afar, or along a long wall, by this part of the screen's width.
    pub fn scroll(&mut self, by: f64) {
        self.flies = FLIES;
        self.aim = self.within(self.aim + by * self.plan.far());
    }

    /// Somebody let go of it, so it goes on for a moment.
    pub fn roll(&mut self) {
        self.scroll(self.speed / self.plan.far() * ROLLS);
    }

    /// Where it is along a long wall, from 0 to 1, and how much of that is seen. None if
    /// that's all of it.
    pub fn along(&self) -> Option<(f64, f64)> {
        let (first, last) = self.plan.span();
        let is = self.plan.kind() == Kind::Long && last > first;
        is.then(|| {
            let seen = self.plan.far() / (self.plan.width + 0.14 * self.plan.far());
            (((self.high - first) / (last - first)).clamp(0.0, 1.0), seen)
        })
    }

    /// Flies there, with both ends as above.
    pub fn fly(&mut self, to: f64) {
        let (first, last) = self.plan.span();
        self.flies = FLIES;
        self.aim = first + (last - first) * to.clamp(0.0, 1.0);
    }

    /// The mouse is there, with both from -1 to 1.
    pub fn look(&mut self, mouse: (f64, f64)) {
        self.mouse = mouse;
    }

    /// Moves everything on. While a show pauses, less time goes by for what's near photos.
    /// Returns whether there's more to come right away.
    pub fn tick(&mut self, seconds: f64, near: f64) -> bool {
        for stop in &mut self.stops {
            stop.since += seconds;
            stop.age += near;
        }
        let there = self.stops.iter().rposition(|stop| stop.since >= stop.takes);
        self.stops.drain(..there.unwrap_or(0));
        let part = 1.0 - (-seconds * FOLLOWS).exp();
        let follow = |from: &mut f64, to: f64, least: f64| {
            *from += (to - *from) * part;
            if (to - *from).abs() < least {
                *from = to;
            }
            *from != to
        };
        let looks = follow(&mut self.eye.0, self.mouse.0, 1e-3);
        let nods = follow(&mut self.eye.1, self.mouse.1, 1e-3);
        let goes = match self.plan.kind() {
            Kind::High => follow(&mut self.high, self.aim, 0.1),
            Kind::Long => self.fly_on(seconds),
        };
        let moves = [looks, nods, goes];
        let far = self.stops.iter().any(|stop| stop.to.is_none());
        self.stops.len() > 1 || far && moves.contains(&true)
    }

    /// Flies along a long wall, which swings around with that. Nothing of it is a jerk.
    fn fly_on(&mut self, seconds: f64) -> bool {
        let most = LEAPS * self.plan.far();
        let left = (self.high - self.aim).clamp(-most, most);
        let rest = (-seconds * self.flies).exp();
        let more = (self.speed + self.flies * left) * seconds;
        self.speed = (self.speed - self.flies * more) * rest;
        self.high = self.aim + (left + more) * rest;
        self.swing += (self.swung() - self.swing) * (1.0 - (-seconds * TURNS_TO).exp());
        let still = (self.high - self.aim).abs() < 0.1 && self.speed.abs() < 1.0;
        if still && self.swing.abs() < 5e-4 {
            (self.high, self.speed, self.swing) = (self.aim, 0.0, 0.0);
            self.flies = FLIES;
            return false;
        }
        true
    }

    /// How far it swings around at this speed.
    fn swung(&self) -> f64 {
        SWINGS * (self.speed / self.plan.far() * FAST).tanh()
    }

    /// Where the camera is once it's there.
    fn rest(&self, stop: &Stop) -> Camera {
        let Some(at) = stop.to else {
            return self.afar(self.high);
        };
        let area = self.plan.area(at);
        let (x, y) = area.middle();
        let left = 1.0 - (stop.age / stop.length).clamp(0.0, 1.0);
        let side = if at.is_multiple_of(2) { 1.0 } else { -1.0 };
        Camera {
            x,
            y,
            wide: area.width.max(area.height * self.plan.screen) * (1.0 + CLOSER * left),
            turn: side * TURNS * left,
            nod: 0.0,
            open: 0.0,
        }
    }

    /// From where many of them are seen.
    fn afar(&self, high: f64) -> Camera {
        let (plan, far) = (&self.plan, self.plan.far());
        // It goes to where the mouse is, so that side is nearer.
        let lean = |(x, y): (f64, f64)| (-self.eye.0 * x, -self.eye.1 * y);
        match plan.kind() {
            Kind::High => {
                let (turn, nod) = lean(AROUND);
                Camera {
                    x: plan.width / 2.0,
                    y: high,
                    wide: far,
                    turn,
                    nod,
                    open: 1.0,
                }
            }
            Kind::Long => {
                let (turn, nod) = lean(SWAYS);
                Camera {
                    x: high,
                    y: plan.height / 2.0 + ABOVE * far / plan.screen,
                    wide: far * (1.0 + AWAY * self.swing.abs() / SWINGS),
                    turn: self.swing + turn,
                    nod,
                    open: 1.0,
                }
            }
        }
    }

    fn camera(&self) -> Camera {
        let mut camera = self.rest(&self.stops[0]);
        for stop in &self.stops[1..] {
            let between = stop.between();
            camera = camera.towards(self.rest(stop), stop.part());
            camera.wide = (camera.wide.ln() + stop.lift * between).exp();
            camera.turn += stop.turn * between;
            camera.nod += stop.nod * between;
            camera.open += (1.0 - camera.open) * between * (stop.lift / 0.5).min(1.0);
        }
        // Somebody in a hurry may change their mind several times on the way.
        camera.turn = soft(camera.turn, 0.5, 0.7);
        camera.nod = soft(camera.nod, 0.4, 0.6);
        let far = self.plan.far();
        camera.wide = far * soft((camera.wide / far).ln(), 0.0, 0.25).exp();
        camera
    }

    /// How much of the camera's attention a photo has.
    fn part(&self, at: usize) -> f64 {
        let part = |sum: f64, stop: &Stop| {
            let own = if stop.to == Some(at) { 1.0 } else { 0.0 };
            sum + (own - sum) * stop.part()
        };
        self.stops.iter().fold(0.0, part)
    }

    /// Photos that are in view or will be soon, the nearest first. `next` is the one that
    /// comes after this.
    pub fn near(&self, next: Option<usize>) -> Vec<usize> {
        let camera = self.camera();
        let mut views = vec![camera];
        let last = self.stops[self.stops.len() - 1];
        if last.to.is_none() && self.high != self.aim {
            views.push(self.afar(self.aim));
        }
        if self.stops.len() > 1 {
            let mut later = self.stops.clone();
            for part in [0.3, 0.5, 0.7, 1.0] {
                for (stop, now) in later.iter_mut().zip(&self.stops) {
                    stop.since = now.since.max(part * stop.takes);
                }
                views.push(self.with(later.clone()).camera());
            }
        }
        if let Some(next) = next.filter(|next| last.to.is_some() && self.reaches(*next)) {
            let here = self.with(vec![Stop {
                since: last.takes,
                ..last
            }]);
            let mut way = here.way(next, 1.0, 1.0);
            for part in [0.3, 0.5, 0.7, 1.0] {
                way.since = part;
                views.push(here.with(vec![here.stops[0], way]).camera());
            }
        }
        let mut near: Vec<usize> = views.iter().flat_map(|view| self.seen(view)).collect();
        near.sort_unstable();
        near.dedup();
        near.sort_by_cached_key(|at| {
            let (x, y) = self.plan.area(*at).middle();
            (x - camera.x).hypot(y - camera.y) as u64
        });
        near
    }

    fn with(&self, stops: Vec<Stop>) -> Self {
        Self {
            plan: self.plan.clone(),
            stops,
            ..*self
        }
    }

    /// Photos that a camera sees, and maybe some beside them.
    fn seen(&self, camera: &Camera) -> Vec<usize> {
        let down = 0.52 / self.plan.screen;
        let corners = [(-0.52, -down), (0.52, -down), (-0.52, down), (0.52, down)];
        let [mut left, mut top] = [f64::INFINITY; 2];
        let [mut right, mut bottom] = [f64::NEG_INFINITY; 2];
        for (x, y) in corners
            .into_iter()
            .filter_map(|corner| camera.under(corner))
        {
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
        self.plan.between((left, top), (right, bottom))
    }

    /// The photo at a place on the screen. Both are parts of its width, from its middle.
    pub fn hit(&self, place: (f64, f64)) -> Option<usize> {
        self.plan.at(self.camera().under(place)?)
    }

    /// The photo beside another one.
    pub fn beside(&self, at: usize, way: (i32, i32)) -> usize {
        match self.plan.has(at) {
            true => self.plan.beside(at, way),
            false => at,
        }
    }

    /// Where to draw a photo of this shape, if it's in view. `raised` says how much it
    /// stands out from the others, from 0 to 1.
    pub fn place(
        &self,
        at: usize,
        shape: f64,
        raised: f64,
        screen: Area,
        target: (u32, u32),
        light: f64,
    ) -> Option<Place> {
        let camera = self.camera();
        let area = self.plan.area(at);
        let (x, y) = area.middle();
        // It may not have the shape that it has room for.
        let grown = 1.0 + RISES * raised;
        let width = area.width.min(area.height * shape) * grown;
        let (across, along) = (width / 2.0, width / shape / 2.0);
        let corners = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)];
        let corners = corners.map(|(a, b)| camera.onto((x + a * across, y + b * along)));
        let [a, b, c, d] = corners;
        let all = [a?, b?, c?, d?];
        let high = 0.5 * screen.height / screen.width;
        if all.iter().all(|p| p.0 < -0.5)
            || all.iter().all(|p| p.0 > 0.5)
            || all.iter().all(|p| p.1 < -high)
            || all.iter().all(|p| p.1 > high)
        {
            return None;
        }
        let (lit, shine) = match self.plan.kind() {
            Kind::High => (LIT, 0.0),
            // Only what's right above the floor is seen in it.
            Kind::Long if area.y + area.height > self.plan.height - 1.0 => (BRIGHT, SHINE),
            Kind::Long => (BRIGHT, 0.0),
        };
        let around = DIM + (lit - DIM) * camera.open;
        let own = self.part(at).max(raised);
        let [right, down, back] = camera.to((x, y));
        // What's further away gets less.
        let light = light * (around + (1.0 - around) * own) / (1.0 + 0.8 * back.max(0.0));
        if light <= 0.0 {
            return None;
        }
        let (wide, middle) = (screen.width, screen.middle());
        let size = [2.0 * across, 2.0 * along].map(|v| v / camera.wide * wide);
        let place = [
            middle.0 + right * wide - size[0] / 2.0,
            middle.1 + down * wide - size[1] / 2.0,
            size[0],
            size[1],
        ];
        let [right, down] = camera.axes().map(|axis| axis.map(|v| v as f32));
        let tilt = Tilt {
            right,
            down,
            back: (back * wide) as f32,
            eye: [middle.0, middle.1, EYE * wide].map(|v| v as f32),
            light: light as f32,
            mirror: (shine * camera.open) as f32,
        };
        Some(Place {
            tilt: Some(tilt),
            ..Place::new(place.map(|v| v as f32), target)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 1440.0,
        height: 900.0,
    };

    /// Photos of several shapes, and some that nobody knows the shape of.
    fn plan(count: usize) -> Arc<Plan> {
        hung(Kind::High, count)
    }

    fn hung(kind: Kind, count: usize) -> Arc<Plan> {
        let shapes = [1.5, 0.667, 1.333, 0.0, 1.778, 0.75, 1.0, 3.2];
        let shapes = (0..count).map(|at| shapes[at * 7 % 8]);
        Arc::new(Plan::new(kind, 0, shapes, 1.6))
    }

    fn apart(a: Camera, b: Camera) -> f64 {
        let far = (a.x - b.x).hypot(a.y - b.y) / a.wide.min(b.wide);
        far + (a.wide / b.wide).ln().abs() + (a.turn - b.turn).abs() + (a.nod - b.nod).abs()
    }

    #[test]
    fn the_next_photo_is_always_beside_the_last() {
        for count in [1, 2, 3, 7, 40, 500] {
            let plan = plan(count);
            let around = |area: Area| Area {
                x: area.x - 4.0,
                y: area.y - 4.0,
                width: area.width + 8.0,
                height: area.height + 8.0,
            };
            for at in 0..count {
                let area = plan.area(at);
                assert!(area.width > 50.0 && area.height > 50.0, "{area:?}");
                assert_eq!(plan.at(area.middle()), Some(at));
                if at + 1 < count {
                    let both = around(area).within(around(plan.area(at + 1)));
                    assert!(both.width > 0.0 && both.height > 0.0, "{at} of {count}");
                }
            }
            // Few of them have about the shape of a screen, and many are as wide as it.
            let wide = plan.width / plan.height;
            assert!(
                count == 500 || (0.8..3.2).contains(&wide),
                "{count}: {wide}"
            );
            assert!(plan.width <= plan.far());
        }
        assert_eq!(plan(0).at((10.0, 10.0)), None);
    }

    #[test]
    fn keys_go_to_what_is_beside_a_photo() {
        let plan = plan(60);
        for at in 0..60 {
            let here = plan.area(at);
            for way in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let to = plan.beside(at, way);
                let there = plan.area(to);
                let (right, down) = (there.x - here.x, there.y - here.y);
                if to != at {
                    let (right, down) = (right.signum() as i32, down.signum() as i32);
                    assert!(if way.0 != 0 {
                        right == way.0
                    } else {
                        down == way.1
                    });
                }
                // It only stays at the edge.
                let Photos::High(rows) = &plan.photos else {
                    panic!("{plan:?}");
                };
                let on = rows.row_of(at as u32).is_multiple_of(2) == (way.0 > 0);
                let edge = match way {
                    (1, _) => here.x + here.width > plan.width - 20.0 || at == 59 && on,
                    (-1, _) => here.x < 1.0 || at == 59 && on,
                    (_, 1) => here.y + here.height > plan.height - 20.0,
                    _ => here.y < 1.0,
                };
                assert_eq!(to == at, edge, "{at} {way:?}");
            }
        }
    }

    #[test]
    fn what_is_seen_somewhere_is_what_is_there() {
        let camera = Camera {
            x: 700.0,
            y: 400.0,
            wide: 2000.0,
            turn: 0.4,
            nod: -0.3,
            open: 1.0,
        };
        for place in [(0.0, 0.0), (300.0, 900.0), (1500.0, 100.0), (700.0, 400.0)] {
            let seen = camera.onto(place).unwrap();
            let (x, y) = camera.under(seen).unwrap();
            assert!((x - place.0).hypot(y - place.1) < 1e-6, "{place:?}");
        }
        assert_eq!(camera.onto((700.0, 400.0)), Some((0.0, 0.0)));
        // The right side is further away, and so is the top.
        assert!(camera.to((1000.0, 400.0))[2] > 0.0 && camera.to((700.0, 100.0))[2] > 0.0);

        // Nothing that can be seen is left out.
        let plan = plan(300);
        let mut wall = Wall::new(plan.clone(), 120, None);
        for mouse in [(0.0, 0.0), (1.0, 1.0), (-1.0, 1.0), (0.3, -1.0)] {
            wall.look(mouse);
            while wall.tick(0.1, 0.1) {}
            let near = wall.near(None);
            let place = |at| wall.place(at, 1.5, 0.0, SCREEN, (1440, 900), 1.0);
            let seen: Vec<usize> = (0..300).filter(|at| place(*at).is_some()).collect();
            assert!(
                seen.len() > 15 && near.len() < 80,
                "{} {}",
                seen.len(),
                near.len()
            );
            assert!(seen.iter().all(|at| near.contains(at)), "{seen:?} {near:?}");
        }
    }

    #[test]
    fn a_photo_that_is_up_fits_the_screen() {
        for at in 0..8 {
            let plan = plan(40);
            let mut wall = Wall::new(plan.clone(), at, Some(5.0));
            let area = plan.area(at);
            let shape = area.width / area.height;
            let (fit, high) = (1440.0f64.min(900.0 * shape), 900.0f64.min(1440.0 / shape));
            for (age, smaller) in [(0.0, 1.0 + CLOSER), (5.0, 1.0)] {
                wall.tick(age, age);
                let place = wall
                    .place(at, shape, 0.0, SCREEN, (1440, 900), 1.0)
                    .unwrap();
                let wide = place.width as f64 * smaller;
                assert!((wide - fit).abs() < 0.01, "{at}: {wide}, not {fit}");
                let tilt = place.tilt.unwrap();
                assert_eq!((tilt.light, tilt.back), (1.0, 0.0));
            }
            let place = wall
                .place(at, shape, 0.0, SCREEN, (1440, 900), 1.0)
                .unwrap();
            assert!((place.x as f64 - (1440.0 - fit) / 2.0).abs() < 0.01);
            assert!((place.y as f64 - (900.0 - high) / 2.0).abs() < 0.01);
            assert_eq!(place.tilt.unwrap().right, [1.0, 0.0, 0.0]);
            // The one beside it has much less light.
            let other = wall.place(at + 1, 1.5, 0.0, SCREEN, (1440, 900), 1.0);
            assert!(other.is_none_or(|other| other.tilt.unwrap().light < 0.06));
        }
    }

    #[test]
    fn the_camera_never_jumps() {
        // Whenever somebody changes their mind, and to whatever.
        let minds = [(1, 0.9), (2, 0.3), (3, 0.07), (4, 0.02)];
        let plans = [Kind::High, Kind::Long].map(|kind| hung(kind, 200));
        for (plan, (seed, pause)) in plans.iter().flat_map(|p| minds.map(|mind| (p, mind))) {
            let mut wall = Wall::new(plan.clone(), 3, Some(6.0));
            let (mut last, mut speed, mut at) = (wall.camera(), 0.0, 3);
            for step in 0..600 {
                if step % (pause * 120.0) as usize == 0 {
                    at = (at + 1 + step * seed % 3) % 30;
                    match step * seed % 5 {
                        0 => wall.stand_back(at, 1.0),
                        _ => wall.go(at, 1.0, 6.0),
                    }
                    assert!(apart(last, wall.camera()) < 1e-9);
                }
                wall.look(((step as f64 / 50.0).sin(), (step as f64 / 30.0).cos()));
                wall.tick(1.0 / 120.0, 1.0 / 120.0);
                let camera = wall.camera();
                let moved = apart(last, camera);
                let (most, more) = if pause < 0.05 {
                    (0.3, 0.1)
                } else {
                    (0.13, 0.03)
                };
                assert!(moved < most, "{seed} {step}: {moved}");
                // It doesn't start or stop from one moment to the next either.
                assert!(
                    (moved - speed).abs() < more,
                    "{seed} {step}: {speed} {moved}"
                );
                assert!(camera.wide <= 1.3 * plan.far() && camera.wide > 200.0);
                (last, speed) = (camera, moved);
            }
        }
    }

    #[test]
    fn both_photos_are_seen_on_the_way() {
        let plan = plan(200);
        for (from, to) in [(0, 1), (10, 11), (30, 31), (31, 30), (50, 80)] {
            let mut wall = Wall::new(plan.clone(), from, Some(5.0));
            let near = wall.near(Some(to));
            assert!(wall.reaches(to));
            wall.go(to, 1.0, 5.0);
            let mut apart = 0.0f64;
            for step in 0..100 {
                wall.tick(0.01, 0.01);
                // Whatever can be seen has been asked for before.
                let place = |at| wall.place(at, 1.5, 0.0, SCREEN, (1440, 900), 1.0);
                let missing = (0..200).filter(|at| place(*at).is_some() && !near.contains(at));
                assert_eq!(missing.count(), 0, "{from} to {to}, {step}");
                if step == 49 {
                    assert!(place(from).is_some() && place(to).is_some());
                }
                let camera = wall.camera();
                apart = apart.max(camera.turn.abs().max(camera.nod.abs()));
            }
            assert!(apart > 0.15, "{from} to {to}: {apart}");
            assert_eq!(wall.stops.len(), 1);
            assert_eq!(wall.stops[0].to, Some(to));
        }
        // From one end of a long wall to the other, nobody could follow.
        assert!(!Wall::new(plan, 199, Some(5.0)).reaches(0));
    }

    #[test]
    fn a_wall_goes_up_and_down_and_not_further() {
        let plan = plan(400);
        let mut wall = Wall::new(plan.clone(), 0, None);
        let settle = |wall: &mut Wall| while wall.tick(0.1, 0.1) {};
        settle(&mut wall);
        let top = wall.hit((0.0, 0.0)).unwrap();
        wall.scroll(0.3);
        settle(&mut wall);
        let below = wall.hit((0.0, 0.0)).unwrap();
        assert!(plan.area(below).y > plan.area(top).y + 200.0);
        wall.scroll(1e6);
        settle(&mut wall);
        assert!(
            wall.place(399, 1.5, 0.0, SCREEN, (1440, 900), 1.0)
                .is_some()
        );
        wall.scroll(-1e6);
        settle(&mut wall);
        assert_eq!(wall.hit((0.0, 0.0)), Some(top));
        // What the keys go to comes into view.
        wall.show(200);
        settle(&mut wall);
        let place = wall.place(200, 1.5, 0.0, SCREEN, (1440, 900), 1.0).unwrap();
        assert!(place.y > 0.0 && place.y + place.height < 900.0, "{place:?}");
        // All of few photos are seen at once.
        let few = Wall::new(self::plan(9), 0, None);
        let seen = (0..9).filter(|at| few.place(*at, 1.5, 0.0, SCREEN, (1440, 900), 1.0).is_some());
        assert_eq!(seen.count(), 9);
        // Also if one of them stands out.
        for (count, at) in (1..40).flat_map(|count| (0..count).map(move |at| (count, at))) {
            let wall = Wall::new(self::plan(count), at, None);
            if wall.plan.height * 1.6 < wall.plan.far() {
                let place = wall.place(at, 1.0, 1.0, SCREEN, (1440, 900), 1.0).unwrap();
                assert!(
                    place.y > 0.0 && place.y + place.height < 900.0,
                    "{at} of {count}"
                );
            }
        }
    }
    fn settle(wall: &mut Wall) {
        for _ in 0..1000 {
            if !wall.tick(0.02, 0.02) {
                return;
            }
        }
        panic!("it never rests");
    }

    #[test]
    fn a_long_wall_has_three_rows_and_every_photo_once() {
        for count in [1, 2, 4, 9, 300] {
            let plan = hung(Kind::Long, count);
            let all: Vec<Area> = (0..count).map(|at| plan.area(at)).collect();
            for (at, area) in all.iter().enumerate() {
                assert_eq!(plan.at(area.middle()), Some(at));
                let over = |other: &&Area| area.within(**other).width * area.within(**other).height;
                let sum: f64 = all.iter().map(|other| over(&other)).sum();
                assert!(
                    (sum - area.width * area.height).abs() < 1e-6,
                    "{at} of {count}"
                );
                // The next one is near, whatever they look like.
                if let Some(next) = all.get(at + 1) {
                    assert!((next.x - area.x).abs() < 3.5 * ROW, "{at} of {count}");
                }
            }
            // All rows are about as long as each other.
            let Photos::Long(lanes) = &plan.photos else {
                panic!("{plan:?}");
            };
            let last = |lane: &Vec<u32>| all[*lane.last().unwrap() as usize];
            let ends = lanes
                .lanes
                .iter()
                .map(|lane| last(lane).x + last(lane).width);
            assert!(ends.clone().all(|end| end > plan.width - 3.5 * ROW));
            assert_eq!(
                ends.count(),
                count.div_ceil(3).clamp(1, 3).min(count),
                "{count}"
            );
        }
        assert_eq!(hung(Kind::Long, 0).at((10.0, 10.0)), None);
        // With the keys, each way and back again. Only the ends stay where they are.
        let plan = hung(Kind::Long, 60);
        for at in 0..60 {
            let here = plan.area(at).middle();
            for way in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let to = plan.beside(at, way);
                let there = plan.area(to).middle();
                let (right, down) = (there.0 - here.0, there.1 - here.1);
                let edge = match way {
                    (1, _) => here.0 > plan.width - 5.0 * ROW,
                    (-1, _) => plan.area(at).x == 0.0,
                    (_, 1) => here.1 > 2.0 * ROW,
                    _ => here.1 < ROW,
                };
                let is = match way.0 {
                    0 => down.signum() as i32 == way.1 && right.abs() < 3.5 * ROW,
                    _ => right.signum() as i32 == way.0 && down == 0.0,
                };
                assert!(if to == at { edge } else { is }, "{at} {way:?}: {to}");
            }
        }
    }

    #[test]
    fn a_long_wall_swings_around_while_somebody_flies_along_it() {
        let plan = hung(Kind::Long, 400);
        let mut wall = Wall::new(plan.clone(), 200, None);
        settle(&mut wall);
        let front = wall.camera();
        assert_eq!((front.turn, front.nod), (0.0, 0.0));
        // All of its height is there, and some of the floor.
        let high = |wall: &Wall, y: f64| {
            let camera = wall.camera();
            camera.onto((camera.x, y)).unwrap().1 * 1.6
        };
        let (top, floor) = (high(&wall, 0.0), high(&wall, plan.height));
        assert!((-0.5..-0.35).contains(&top) && (0.2..0.4).contains(&floor));
        for way in [1.0, -1.0] {
            let from = wall.camera();
            let (mut last, mut most) = (from, 0.0f64);
            for part in 0..60 {
                // Some fingers that swipe over a trackpad.
                if part < 20 {
                    wall.scroll(way * 0.15);
                }
                wall.tick(1.0 / 60.0, 0.0);
                let camera = wall.camera();
                assert!((camera.turn - last.turn).abs() < 0.08);
                assert!((camera.x - last.x) * way >= -1.0);
                most = most.max(camera.turn * way);
                // What's seen has been asked for.
                let near = wall.near(None);
                let place = |at| wall.place(at, 1.5, 0.0, SCREEN, (1440, 900), 1.0);
                assert!((0..400).all(|at| place(at).is_none() || near.contains(&at)));
                assert!(near.len() < 120, "{}", near.len());
                last = camera;
            }
            // The side that it goes to is further away.
            assert!((0.4..0.8).contains(&most), "{most}");
            settle(&mut wall);
            let there = wall.camera();
            assert!(there.turn == 0.0 && (there.x - from.x - way * 3.0 * plan.far()).abs() < 1.0);
        }
        // It goes on for a moment if somebody lets go of it, and has two ends.
        let from = wall.camera().x;
        wall.speed = plan.far();
        wall.roll();
        settle(&mut wall);
        assert!(wall.camera().x > from + 0.2 * plan.far());
        for (to, at) in [(0.0, 0), (1.0, 399)] {
            wall.fly(to);
            settle(&mut wall);
            assert_eq!(wall.along().unwrap().0, to);
            wall.scroll(if to == 0.0 { -5.0 } else { 5.0 });
            settle(&mut wall);
            assert_eq!(wall.along().unwrap().0, to);
            let place = wall.place(at, 1.5, 0.0, SCREEN, (1440, 900), 1.0);
            assert!(place.is_some());
        }
        // A short one is all there, and doesn't go anywhere.
        let mut few = Wall::new(hung(Kind::Long, 7), 0, None);
        assert_eq!(few.along(), None);
        few.scroll(1.0);
        settle(&mut few);
        assert!((0..7).all(|at| {
            let place = few.place(at, 1.0, 1.0, SCREEN, (1440, 900), 1.0);
            place.is_some_and(|place| place.x > 0.0 && place.x + place.width < 1440.0)
        }));
    }

    #[test]
    fn only_what_stands_on_the_floor_is_seen_in_it() {
        let plan = hung(Kind::Long, 30);
        let wall = Wall::new(plan.clone(), 0, None);
        let mirror = |at| {
            let place = wall.place(at, 1.5, 0.0, SCREEN, (1440, 900), 1.0)?;
            Some(place.tilt?.mirror > 0.0)
        };
        let seen: Vec<_> = (0..30).filter_map(|at| Some((at, mirror(at)?))).collect();
        assert!(seen.len() > 8 && seen.iter().any(|one| one.1));
        for (at, shines) in seen {
            let low = plan.area(at).y + ROW > plan.height - 1.0;
            assert_eq!(shines, low, "{at}");
        }
        // Who is near a photo doesn't see the floor.
        let near = Wall::new(plan, 2, Some(5.0));
        let place = near.place(2, 1.5, 0.0, SCREEN, (1440, 900), 1.0).unwrap();
        assert_eq!(place.tilt.unwrap().mirror, 0.0);
    }
}
