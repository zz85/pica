//! Photos on a line of time, like places on a map.
//!
//! Time is cut into parts of the same length, such as days, and the photos of each
//! stand in a pile. The more there are, the higher it is, but it only has room
//! for the best of them. Going closer cuts time into shorter parts. So there are
//! more piles, with more of the photos in them, and all of them get larger.
//!
//! Where nothing was taken, there's a gap as long as that took. Gaps can also be
//! left out: then the piles stand next to each other, and what's in between only
//! moves them apart a bit. See [`Row`].

use crate::{
    calendar::{STEPS, Step},
    layout::{Area, gap},
    lens::{Lens, Seen},
    popover::{self, Popover},
    renderer::find,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    sync::Arc,
};

/// When photos were taken, and which of them say most.
#[derive(Clone, Default)]
pub struct Times {
    pub photos: Arc<[u32]>,
    /// In milliseconds since 1970 by the clock on the wall, newest first unless it
    /// says otherwise. The first one is always on the left.
    pub taken: Arc<[i64]>,
    pub oldest_first: bool,
    /// The higher, the longer a photo stays while going away. By chance if there's
    /// nothing.
    pub worth: Arc<[u32]>,
    /// Width divided by height of each. All are square if there are none.
    pub shapes: Arc<[f32]>,
}

/// The least width of a pile, in points, when years are in view, and when it's an
/// hour.
const NARROW: f64 = 46.0;
const WIDE: f64 = 120.0;
/// How many milliseconds a point has then.
const YEARS: f64 = 2.6e8;
const AN_HOUR: f64 = 3000.0;
/// Photos aren't larger than this, or than so many times the least.
const SMALLEST_MOST: f64 = 138.0;
const MOST_LARGER: f64 = 1.7;
/// The same if piles don't show all of their photos that way.
const CROWDED_MOST: f64 = 110.0;
/// How much room gaps get when they're left out: this much each time they're twice
/// as long, up to a whole pile.
const APART: f64 = 0.2;
/// Going further than so many piles goes to the end.
const FURTHEST: usize = 4000;
/// How large a photo gets below the mouse.
const LARGE: f64 = 190.0;
/// Room above the piles, and for the dates, the names and the overview below.
const SKY: f64 = 46.0;
pub const DATES: f64 = 36.0;
pub const NAMES: f64 = 24.0;
pub const OVERVIEW: f64 = 46.0;
/// Room beside the first and the last photo when all are in view, and close up. Their
/// piles reach further out, and get larger.
const SIDE: f64 = 64.0;
const CLOSE_SIDE: f64 = 214.0;
/// How wide a second gets.
const CLOSEST: f64 = 160.0;
/// The least there is to see at once, in milliseconds.
const SHORTEST: i64 = 60_000;
/// No screen has room for more in one pile.
const MOST: usize = 64;
/// Piles as large as this one of a hundred are as high as there's room.
const CROWDED: f64 = 0.95;
/// Seconds that photos take to come and go.
const COME: f64 = 0.15;
const GO: f64 = 0.12;
/// How fast they get to another place. In 0.2 seconds, most of it is done.
const PULL: f64 = 26.0;
/// The same for the lens, which waits until everything is at rest.
const FOCUS: f64 = 0.14;
const REST: f64 = 0.12;
/// How long moving on by itself takes, in seconds.
const GLIDE: f64 = 0.32;
/// Later than anything.
const NOWHERE: (f64, f64) = (f64::INFINITY, f64::INFINITY);
/// Photos that are far from all others are left out at first. That's at most one in
/// so many of them, and only if it saves this part of all the time there is.
const RARE: usize = 1000;
const SAVES: f64 = 0.2;
/// Room for a button that brings them back.
const BUTTON: f64 = 88.0;

/// A photo in the last frame.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub photo: u32,
    pub position: u32,
    /// With the gap, as in [`Layout::slot_of`](crate::Layout::slot_of).
    pub area: Area,
    pub shape: f32,
    pub alpha: f64,
    /// How far it's larger because of the mouse, from 0 to 1.
    pub focused: f64,
    pub depth: Depth,
}

/// What a photo is in front of. Those that come forward are also in their pile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Pile,
    /// Behind the one below the mouse.
    Behind,
    Front,
}

/// The photos of one part of time.
#[derive(Clone, Copy, Debug)]
pub struct Pile {
    pub from: i64,
    pub to: i64,
    pub photos: u32,
    /// How many of them it has room for.
    pub shown: u32,
    /// The middle of its top, as seen through the lens.
    pub x: f64,
    pub top: f64,
    /// How much of the lens it's in, from 0 to 1.
    pub focused: f64,
}

/// Where to go from a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Towards the beginning of the list, or its end.
    Back,
    On,
    Up,
    Down,
}

/// A photo that is in a pile, or was a moment ago.
#[derive(Clone, Copy)]
struct Shown {
    position: u32,
    shape: f32,
    /// The middle of its pile, and where that was in the last frame.
    time: f64,
    x: f64,
    row: f64,
    /// How far it still is from there, in pixels.
    dx: Rest,
    dy: Rest,
    there: f64,
    turn: u32,
}

/// How far something is from where it should be, and how fast that changes. It
/// starts slowly, and never goes past.
#[derive(Clone, Copy, Default, PartialEq)]
struct Rest {
    far: f64,
    speed: f64,
}

impl Rest {
    fn tick(&mut self, seconds: f64, near: f64) {
        let pull = self.speed + PULL * self.far;
        let left = (-PULL * seconds).exp();
        self.far = (self.far + pull * seconds) * left;
        self.speed = (self.speed - PULL * pull * seconds) * left;
        if self.far.abs() < near && self.speed.abs() < near * PULL {
            *self = Self::default();
        }
    }

    fn is_over(&self) -> bool {
        *self == Self::default()
    }
}

/// The best photos of each part of time, by its step and start.
type Best = HashMap<(usize, i64), Arc<[u32]>>;

/// Part of the time, by its middle and how many pixels a millisecond has.
pub(crate) type Sight = (f64, f64);

enum Flight {
    /// From one place to another.
    Path { from: Sight, to: Sight },
    /// Closer to something that stays where it is, or goes from one place on screen
    /// to another.
    Zoom {
        time: f64,
        x: (f64, f64),
        from: f64,
        to: f64,
    },
}

/// The piles around some place when gaps are left out. Each is as wide as any
/// other, and is counted from the first one here.
#[derive(Clone, Default)]
struct Row {
    /// When each starts and ends, and its place.
    piles: Vec<(i64, i64, f64)>,
    middle: f64,
    /// How wide they are, in pixels.
    pitch: f64,
    /// How long they are for those that aren't here.
    length: f64,
}

impl Row {
    /// How far a moment is from the middle, in pixels.
    fn far(&self, time: f64) -> f64 {
        let after = self.piles.partition_point(|pile| pile.0 as f64 <= time);
        let place = match (
            after.checked_sub(1).map(|at| self.piles[at]),
            self.piles.get(after),
        ) {
            (Some((from, to, place)), _) if time <= to as f64 => {
                place + (time - from as f64) / (to - from) as f64
            }
            (Some((_, to, place)), Some((next, _, after))) => {
                let part = (time - to as f64) / (*next - to) as f64;
                place + 1.0 + (after - place - 1.0) * part
            }
            (Some((_, to, place)), None) => place + 1.0 + (time - to as f64) / self.length,
            (None, Some((from, _, place))) => place - (*from as f64 - time) / self.length,
            (None, None) => 0.0,
        };
        (place - self.middle) * self.pitch
    }
}

pub struct Timeline {
    times: Times,
    /// How many photos there are long before and long after all others, and whether
    /// they're there as well.
    strays: (u32, u32),
    with_strays: bool,
    /// Whether gaps are left out, and the piles in view then.
    skips: bool,
    row: Row,
    /// How small everything gets then, once that's known.
    widest: Cell<Option<f64>>,
    /// Piles are somewhere else than in the last frame, and not because of moving
    /// or zooming.
    rearranged: bool,
    width: f64,
    height: f64,
    covered: f64,
    /// Pixels per point.
    scale: f64,
    middle: f64,
    zoom: f64,
    /// All of it is in view, and stays that way.
    whole: bool,
    /// What was in view before that.
    before: Option<Sight>,
    /// On the way somewhere, how much of it is done, and how long all takes.
    flight: Option<(Flight, f64, f64)>,
    /// Moves on by itself, in pixels per second.
    glide: f64,
    /// Seconds since something moved.
    rest: f64,
    pointer: Option<(f64, f64)>,
    /// The middle of the lens, how far that still is from there, how strong it is,
    /// and what's below it.
    lens: (f64, f64),
    aside: (Rest, Rest),
    strength: f64,
    focus: Option<u32>,
    /// Whether there is one. Without it, the photo below the mouse comes forward,
    /// and these are the ones that did, the last one in front.
    bends: bool,
    popovers: Vec<Popover>,
    /// A photo that's shown however good others are, with its position.
    pinned: Option<(u32, u32)>,
    /// The photo below the mouse when zooming began, and where the mouse was.
    held: Option<(u32, f64)>,
    best: RefCell<Best>,
    /// How many photos a high pile has, for each step.
    crowds: [Cell<Option<f64>>; STEPS.len()],
    step: usize,
    /// How much larger photos still are than they should be, as a logarithm.
    extra: Rest,
    /// What was in view in the last frame.
    seen: (f64, f64),
    turn: u32,
    shown: HashMap<u32, Shown>,
    placed: Vec<Placed>,
    piles: Vec<Pile>,
    /// How many photos there are all along the overview, from 0 to 1.
    overview: Vec<f32>,
}

/// Starts and ends slowly.
pub(crate) fn smooth(part: f64) -> f64 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// Goes from one view to another and never too fast to follow: far away, it goes
/// out first. By van Wijk and Nuij, "Smooth and efficient zooming and panning".
pub(crate) fn fly(from: Sight, to: Sight, width: f64, part: f64) -> (Sight, f64) {
    const BEND: f64 = 1.4;
    let (w0, w1) = (width / from.1, width / to.1);
    let far = (to.0 - from.0).abs();
    if far < w0 * 1e-6 {
        let length = (w1 / w0).ln().abs() / BEND;
        return ((to.0, from.1 * (to.1 / from.1).powf(part)), length);
    }
    let square = BEND * BEND;
    let b = |w: f64, sign: f64| {
        (w1 * w1 - w0 * w0 + sign * square * square * far * far) / (2.0 * w * square * far)
    };
    let r = |b: f64| ((b * b + 1.0).sqrt() - b).ln();
    let (r0, r1) = (r(b(w0, 1.0)), r(b(w1, -1.0)));
    let length = (r1 - r0) / BEND;
    let at = BEND * length * part + r0;
    let gone = w0 / square * (r0.cosh() * at.tanh() - r0.sinh());
    let span = w0 * r0.cosh() / at.cosh();
    (
        (from.0 + gone * (to.0 - from.0).signum(), width / span),
        length,
    )
}

/// The positions of the photos that are worth most, from the best on.
fn best(range: Range<u32>, worth: impl Fn(u32) -> u32) -> Arc<[u32]> {
    let mut found: Vec<(u32, u32)> = Vec::with_capacity(MOST + 1);
    let mut least = None;
    for position in range {
        let worth = worth(position);
        // Nearly all of them end here.
        if least.is_some_and(|least| worth <= least) {
            continue;
        }
        let at = found.partition_point(|(other, _)| *other >= worth);
        found.insert(at, (worth, position));
        if found.len() > MOST {
            found.pop();
        }
        if found.len() == MOST {
            least = found.last().map(|last| last.0);
        }
    }
    found.into_iter().map(|(_, position)| position).collect()
}

/// How many photos at one end are so far away from the others that leaving them out
/// saves a lot of time. `at` tells when each was taken, beginning at that end.
fn strays(photos: usize, at: impl Fn(usize) -> i64) -> u32 {
    if photos < 50 {
        return 0;
    }
    let few = (photos / RARE).max(1);
    let all = at(0).abs_diff(at(photos - 1)).max(1) as f64;
    let saved = |left_out: usize| at(0).abs_diff(at(left_out)) as f64 / all;
    // Many have to save more.
    let gain = |n: &usize| saved(*n) - 0.1 * *n as f64 / few as f64;
    let best = (1..=few).max_by(|a, b| gain(a).total_cmp(&gain(b)));
    best.filter(|n| saved(*n) >= SAVES).unwrap_or(0) as u32
}

impl Timeline {
    pub fn new() -> Self {
        Self {
            times: Times::default(),
            strays: (0, 0),
            with_strays: false,
            skips: false,
            row: Row::default(),
            widest: Cell::default(),
            rearranged: false,
            width: 1.0,
            height: 1.0,
            covered: 0.0,
            scale: 1.0,
            middle: 0.0,
            zoom: 1.0,
            whole: true,
            before: None,
            flight: None,
            glide: 0.0,
            rest: 0.0,
            pointer: None,
            lens: (0.0, 0.0),
            aside: Default::default(),
            strength: 0.0,
            focus: None,
            bends: true,
            popovers: Vec::new(),
            pinned: None,
            held: None,
            best: RefCell::default(),
            crowds: Default::default(),
            step: 0,
            extra: Rest::default(),
            seen: NOWHERE,
            turn: 0,
            shown: HashMap::new(),
            placed: Vec::new(),
            piles: Vec::new(),
            overview: Vec::new(),
        }
    }

    pub fn resize(&mut self, width: f64, height: f64, scale: f64) {
        self.zoom *= scale / self.scale;
        (self.width, self.height, self.scale) = (width.max(1.0), height.max(1.0), scale);
        self.overview.clear();
        self.widest.set(None);
        self.land();
        self.keep_in_view();
    }

    pub fn set_covered(&mut self, covered: f64) {
        self.covered = covered;
    }

    /// Changes which photos there are. What's in view stays, or else it's all of
    /// them.
    pub fn relist(&mut self, times: Times, keep_place: bool) {
        self.times = times;
        if self.times.taken.len() != self.times.photos.len() {
            // Nobody knows when they were taken.
            self.times.taken = vec![0; self.times.photos.len()].into();
        }
        self.best.borrow_mut().clear();
        self.crowds = Default::default();
        self.overview.clear();
        self.widest.set(None);
        self.rearranged = self.skips;
        self.held = None;
        let photo = self.pinned.take().map(|(photo, _)| photo);
        self.pinned = photo.and_then(|photo| Some((photo, find(&self.times.photos, photo)?)));
        self.focus = None;
        let (taken, count) = (&self.times.taken, self.times.taken.len());
        let first = strays(count, |i| taken[i]);
        let last = strays(count, |i| taken[count - 1 - i]);
        self.strays = self.in_time(first, last);
        if !keep_place {
            (self.whole, self.before, self.flight) = (true, None, None);
            self.with_strays = false;
        }
        self.keep_in_view();
    }

    /// Starts to show the timeline. If there's a photo to begin with, it's in the
    /// middle.
    pub fn enter(&mut self, photo: Option<u32>) {
        self.rest = 0.0;
        self.pointer = None;
        self.appear();
        if let Some(photo) = photo {
            if self.whole {
                // A season or so.
                self.zoom = self.width / (150.0 * crate::calendar::DAY as f64);
            }
            self.jump_to(photo);
        }
    }

    fn count(&self) -> u32 {
        self.times.photos.len() as u32
    }

    /// Whether everything makes room for the photo below the mouse.
    pub fn bend(&mut self, bends: bool) {
        self.bends = bends;
    }

    /// Leaves out the time between photos, or shows it again. What's in the middle
    /// stays there.
    pub fn skip_gaps(&mut self, skips: bool) {
        if self.skips == skips {
            return;
        }
        let size = self.cell();
        (self.skips, self.before, self.flight) = (skips, None, None);
        (self.glide, self.held, self.rest) = (0.0, None, 0.0);
        self.keep_in_view();
        self.rearranged = true;
        self.step = self.fitting();
        self.extra.far = (self.extra.far + (size / self.cell()).ln()).clamp(-1.0, 1.0);
    }

    pub fn skips_gaps(&self) -> bool {
        self.skips
    }

    /// Which way time goes: 1 if it's to the right, or else -1.
    fn way(&self) -> f64 {
        if self.times.oldest_first { 1.0 } else { -1.0 }
    }

    /// Puts what's on the left and on the right in the order it happened, or the
    /// other way round.
    pub fn in_time<T>(&self, left: T, right: T) -> (T, T) {
        match self.times.oldest_first {
            true => (left, right),
            false => (right, left),
        }
    }

    fn points(&self, points: f64) -> f64 {
        points * self.scale
    }

    /// When the first and the last photo were taken, of those that are there.
    pub fn ends(&self) -> Option<(i64, i64)> {
        self.ends_with(self.with_strays || self.skips)
    }

    /// The same for the overview, which always shows time as it is.
    pub fn overview_ends(&self) -> Option<(i64, i64)> {
        self.ends_with(self.with_strays)
    }

    fn ends_with(&self, strays: bool) -> Option<(i64, i64)> {
        let (first, last) = match strays {
            true => (0, 0),
            false => self.in_time(self.strays.0, self.strays.1),
        };
        let taken = &self.times.taken;
        let last = taken.len().checked_sub(1 + last as usize)?;
        Some(self.in_time(*taken.get(first as usize)?, taken[last]))
    }

    /// How many photos there are long before and long after all others, and whether
    /// they're there as well.
    pub fn strays(&self) -> (u32, u32, bool) {
        // Without gaps, they take no more room than others.
        let (older, newer) = if self.skips { (0, 0) } else { self.strays };
        (older, newer, self.with_strays)
    }

    /// Shows or leaves out the photos that are far from all others.
    pub fn show_strays(&mut self, there: bool) {
        (self.with_strays, self.before) = (there, None);
        self.overview.clear();
        self.fly_to((self.middle, 0.0));
    }

    /// Makes sure that a moment is there to go to.
    fn include(&mut self, time: i64) {
        if (self.ends()).is_some_and(|(from, to)| !(from..=to).contains(&time)) {
            self.with_strays = true;
            self.overview.clear();
        }
    }

    /// From all of it to a second.
    fn zooms(&self) -> (f64, f64) {
        let (from, to) = self.ends().unwrap_or_default();
        let room = (self.width - 2.0 * self.points(SIDE)).max(self.width * 0.5);
        let closest = self.points(CLOSEST) / 1000.0;
        if self.skips {
            let widest = self.widest.get().unwrap_or_else(|| {
                let widest = self.zoom_for(from, to, room);
                self.widest.set(Some(widest));
                widest
            });
            return (widest.min(closest), closest);
        }
        let widest = room / (to - from).max(SHORTEST) as f64;
        (widest.min(closest), closest)
    }

    /// Stays between the first and the last photo.
    fn keep_in_view(&mut self) {
        let (widest, closest) = self.zooms();
        self.zoom = match self.whole {
            true => widest,
            false => self.zoom.clamp(widest, closest),
        };
        self.whole = self.zoom <= widest * 1.0001;
        let (from, to) = self.ends().unwrap_or_default();
        if self.skips {
            self.keep_row_in_view(from, to);
            return;
        }
        let beyond = (self.width / 2.0 - self.side()) / self.zoom;
        let (low, high) = (from as f64 + beyond, to as f64 - beyond);
        self.middle = match low < high && !self.whole {
            true => self.middle.clamp(low, high),
            false => (from as f64 + to as f64) / 2.0,
        };
    }

    /// The same without gaps, where piles begin and end at the sides.
    fn keep_row_in_view(&mut self, from: i64, to: i64) {
        let (step, pitch) = (self.fitting(), self.pitch(self.zoom));
        let (first, last) = (STEPS[step].around(from), STEPS[step].around(to));
        let room = (self.width - 2.0 * self.points(SIDE)).max(self.width * 0.5) / pitch;
        let long = self.distance(step, from, to, room);
        self.middle = match long > room {
            true => {
                let low = self.walk(step, first.0 as f64, room / 2.0);
                let high = self.walk(step, last.1 as f64, -room / 2.0);
                self.middle.clamp(low, high.max(low))
            }
            false => self.walk(step, first.0 as f64, long / 2.0),
        };
        self.row = self.row_at((self.middle, self.zoom));
    }

    /// How wide a pile is without gaps.
    fn pitch(&self, zoom: f64) -> f64 {
        STEPS[self.fitting_at(zoom)].shortest() as f64 * zoom
    }

    /// How much room there is from the start of a pile to that of the next, in
    /// piles, given what's in between.
    fn apart(step: usize, gap: i64) -> f64 {
        let missing = gap as f64 / STEPS[step].shortest() as f64;
        1.0 + (APART * (1.0 + missing).log2()).min(1.0)
    }

    /// The pile with photos after one that ends then, or before one that starts then.
    fn next_pile(&self, step: usize, (from, to): (i64, i64), later: bool) -> Option<(i64, i64)> {
        let taken = &self.times.taken;
        let beside = match (self.times.oldest_first, later) {
            (true, true) => Some(taken.partition_point(|time| *time < to)),
            (true, false) => taken.partition_point(|time| *time < from).checked_sub(1),
            (false, true) => taken.partition_point(|time| *time >= to).checked_sub(1),
            (false, false) => Some(taken.partition_point(|time| *time >= from)),
        };
        Some(STEPS[step].around(*taken.get(beside?)?))
    }

    /// The pile that a moment is in or comes after, and how far it is from its
    /// start, in piles.
    fn locate(&self, step: usize, time: f64) -> Option<((i64, i64), f64)> {
        let length = STEPS[step].shortest() as f64;
        let (from, to) = STEPS[step].around(time as i64);
        if !self.between(from, to).is_empty() {
            return Some(((from, to), (time - from as f64) / (to - from) as f64));
        }
        let before = self.next_pile(step, (from, to), false);
        let after = self.next_pile(step, (from, to), true);
        Some(match (before, after) {
            (Some(before), Some(after)) => {
                let gap = after.0 - before.1;
                let part = (time - before.1 as f64) / gap as f64;
                (before, 1.0 + (Self::apart(step, gap) - 1.0) * part)
            }
            (Some(before), None) => (before, 1.0 + (time - before.1 as f64) / length),
            (None, Some(after)) => (after, (time - after.0 as f64) / length),
            (None, None) => return None,
        })
    }

    /// The moment that's so many piles later, or earlier.
    fn walk(&self, step: usize, time: f64, piles: f64) -> f64 {
        let length = STEPS[step].shortest() as f64;
        let Some((mut pile, far)) = self.locate(step, time).filter(|_| piles != 0.0) else {
            return time;
        };
        let mut left = far + piles;
        for _ in 0..FURTHEST {
            let (from, to) = pile;
            if left > 1.0 {
                let Some(next) = self.next_pile(step, pile, true) else {
                    return to as f64 + (left - 1.0) * length;
                };
                let apart = Self::apart(step, next.0 - to);
                if left < apart {
                    return to as f64 + (left - 1.0) / (apart - 1.0) * (next.0 - to) as f64;
                }
                (pile, left) = (next, left - apart);
            } else if left < 0.0 {
                let Some(next) = self.next_pile(step, pile, false) else {
                    return from as f64 + left * length;
                };
                let apart = Self::apart(step, from - next.1);
                if -left < apart - 1.0 {
                    return from as f64 + left / (apart - 1.0) * (from - next.1) as f64;
                }
                (pile, left) = (next, left + apart);
            } else {
                return from as f64 + left * (to - from) as f64;
            }
        }
        let (first, last) = self.ends().unwrap_or_default();
        if piles > 0.0 {
            last as f64
        } else {
            first as f64
        }
    }

    /// How many piles there are from one photo to another, or more than `most`.
    fn distance(&self, step: usize, from: i64, to: i64, most: f64) -> f64 {
        let (mut pile, last) = (STEPS[step].around(from), STEPS[step].around(to));
        let mut long = 1.0;
        while pile.0 < last.0 && long <= most {
            let Some(next) = self.next_pile(step, pile, true) else {
                break;
            };
            long += Self::apart(step, next.0 - pile.1);
            pile = next;
        }
        long
    }

    /// How close everything from one photo to another fits into so much room,
    /// without gaps. The finer the piles, the more of them there are.
    fn zoom_for(&self, from: i64, to: i64, room: f64) -> f64 {
        let mut zoom = None;
        for step in (0..STEPS.len()).rev() {
            let (least, below) = (self.least_zoom(step), step.checked_sub(1));
            let length = STEPS[step].shortest() as f64;
            let long = self.distance(step, from, to, room / (length * least));
            let fits = room / (length * long);
            if fits < least {
                break;
            }
            let most = below.map_or(f64::INFINITY, |finer| self.least_zoom(finer) * 0.999_999);
            zoom = Some(fits.min(most));
        }
        zoom.unwrap_or_else(|| self.least_zoom(STEPS.len() - 1))
    }

    /// From where on the piles of a step are wide enough.
    fn least_zoom(&self, step: usize) -> f64 {
        let length = STEPS[step].shortest() as f64;
        let (mut low, mut high) = (self.points(NARROW) / length, self.points(WIDE) / length);
        for _ in 0..40 {
            let zoom = (low * high).sqrt();
            match length * zoom >= self.narrow(step, zoom) {
                true => high = zoom,
                false => low = zoom,
            }
        }
        high
    }

    /// The piles in view from some place, and a few more.
    fn row_at(&self, (middle, zoom): Sight) -> Row {
        let (step, pitch) = (self.fitting_at(zoom), self.pitch(zoom));
        let length = STEPS[step].shortest() as f64;
        let mut row = Row {
            pitch,
            length,
            ..Row::default()
        };
        let Some((start, far)) = self.locate(step, middle) else {
            return row;
        };
        let reach = self.width / 2.0 / pitch + 3.0;
        let (mut pile, mut place) = (start, 0.0);
        while let Some(next) = self
            .next_pile(step, pile, false)
            .filter(|_| place > far - reach)
        {
            place -= Self::apart(step, pile.0 - next.1);
            pile = next;
            row.piles.push((pile.0, pile.1, place));
        }
        row.piles.reverse();
        row.piles.push((start.0, start.1, 0.0));
        (pile, place) = (start, 0.0);
        while let Some(next) = self
            .next_pile(step, pile, true)
            .filter(|_| place < far + reach)
        {
            place += Self::apart(step, next.0 - pile.1);
            pile = next;
            row.piles.push((pile.0, pile.1, place));
        }
        row.middle = far;
        row
    }

    /// Whether all of the timeline is in view.
    pub fn is_whole(&self) -> bool {
        self.whole
    }

    pub fn x_of(&self, time: f64) -> f64 {
        let far = match self.skips {
            true => self.row.far(time),
            false => (time - self.middle) * self.zoom,
        };
        self.width / 2.0 + self.way() * far
    }

    pub fn time_at(&self, x: f64) -> f64 {
        self.beside_time(self.middle, self.zoom, x - self.width / 2.0)
    }

    /// The moment so many pixels to the right of another one.
    fn beside_time(&self, time: f64, zoom: f64, pixels: f64) -> f64 {
        let later = self.way() * pixels;
        match self.skips {
            true => self.walk(self.fitting_at(zoom), time, later / self.pitch(zoom)),
            false => time + later / zoom,
        }
    }

    /// From when to when it is in view.
    pub fn span(&self) -> (f64, f64) {
        self.in_time(self.time_at(0.0), self.time_at(self.width))
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Where the piles stand.
    pub fn ground(&self) -> f64 {
        let below = self.points(DATES + NAMES + OVERVIEW);
        (self.height - self.covered - below).max(self.points(NARROW))
    }

    /// How close it is: 0 when years are in view, and 1 when it's an hour.
    fn near(&self, zoom: f64) -> f64 {
        let near = (YEARS * zoom / self.scale).ln() / (YEARS / AN_HOUR).ln();
        near.clamp(0.0, 1.0)
    }

    /// How far the first and the last photo stay away from the sides, in pixels.
    fn side(&self) -> f64 {
        let side = SIDE + (CLOSE_SIDE - SIDE) * self.near(self.zoom);
        self.points(side).min(self.width / 4.0)
    }

    /// The least width of a pile, in pixels. There are fewer photos the closer it
    /// is, so they can be larger. But only half as much if that would leave some out.
    fn narrow(&self, step: usize, zoom: f64) -> f64 {
        let larger = (WIDE / NARROW).powf(self.near(zoom));
        let least = self.points(NARROW);
        let at_least = least * larger.sqrt();
        (least * larger).min(self.uncrowded(step).max(at_least))
    }

    /// How large photos can be for a high pile to show all that it has.
    fn uncrowded(&self, step: usize) -> f64 {
        (self.ground() - self.points(SKY)) / (self.crowd(step) + 0.01)
    }

    /// The finest step that has room for a photo.
    fn fitting(&self) -> usize {
        self.fitting_at(self.zoom)
    }

    fn fitting_at(&self, zoom: f64) -> usize {
        let least = self.points(NARROW);
        let fits = |step: usize| {
            let wide = STEPS[step].shortest() as f64 * zoom;
            // Finding out how many photos piles have takes longer.
            wide >= least && wide >= self.narrow(step, zoom)
        };
        (0..STEPS.len())
            .find(|step| fits(*step))
            .unwrap_or(STEPS.len() - 1)
    }

    pub fn step(&self) -> Step {
        STEPS[self.fitting()]
    }

    fn size_in(&self, step: usize) -> f64 {
        let size = STEPS[step].shortest() as f64 * self.zoom;
        let narrow = self.narrow(step, self.zoom);
        let most = (narrow * MOST_LARGER).max(self.points(SMALLEST_MOST));
        let all = self.uncrowded(step).max(self.points(CROWDED_MOST));
        size.min(most.min(all)).max(1.0)
    }

    /// How wide photos are when nothing makes them larger, with the gap.
    pub fn cell(&self) -> f64 {
        self.size_in(self.fitting())
    }

    /// How many photos fit into a pile.
    fn rows(&self) -> usize {
        let room = self.ground() - self.points(SKY);
        ((room / self.cell()).floor() as usize).clamp(1, MOST)
    }

    /// How many photos a high pile has.
    fn crowd(&self, step: usize) -> f64 {
        /// Looking at some is enough.
        const SAMPLES: usize = 1024;
        if let Some(crowd) = self.crowds[step].get() {
            return crowd;
        }
        let taken = &self.times.taken;
        let every = (taken.len() / SAMPLES).max(1);
        let mut piles: Vec<(u32, f64)> = Vec::new();
        let mut last = None;
        for time in taken.iter().step_by(every) {
            let (from, to) = STEPS[step].around(*time);
            if last.replace(from) != Some(from) {
                let photos = self.between(from, to).len() as u32;
                // Small ones are found less often than there are.
                piles.push((photos, (every as f64 / photos as f64).max(1.0)));
            }
        }
        piles.sort_unstable_by_key(|pile| pile.0);
        let all: f64 = piles.iter().map(|pile| pile.1).sum();
        let mut before = 0.0;
        let high = piles.iter().find(|(_, weight)| {
            before += weight;
            before >= all * CROWDED
        });
        let crowd = high.map_or(1.0, |pile| pile.0 as f64);
        self.crowds[step].set(Some(crowd));
        crowd
    }

    /// The positions of all photos from one moment to another.
    pub fn between(&self, from: i64, to: i64) -> Range<u32> {
        let taken = &self.times.taken;
        let (start, end) = match self.times.oldest_first {
            true => (
                taken.partition_point(|time| *time < from),
                taken.partition_point(|time| *time < to),
            ),
            false => (
                taken.partition_point(|time| *time >= to),
                taken.partition_point(|time| *time >= from),
            ),
        };
        start as u32..end.max(start) as u32
    }

    /// The positions of the photos that a pile shows, from the ground up. The best
    /// is at the bottom. Its photos come first in whatever pile they are in when
    /// that is cut into several, so none of them ever has to pass another.
    fn pile(&self, step: usize, from: i64, photos: Range<u32>) -> Vec<u32> {
        let mut cache = self.best.borrow_mut();
        if cache.len() > 4096 {
            cache.clear();
        }
        let best = cache.entry((step, from)).or_insert_with(|| {
            let worth = &self.times.worth;
            match worth.len() == self.times.photos.len() {
                true => best(photos.clone(), |at| worth[at as usize]),
                false => best(photos.clone(), |at| at.wrapping_mul(0x9E37_79B9)),
            }
        });
        let rows = self.rows();
        let part = (photos.len() as f64 / self.crowd(step)).sqrt();
        let high = (rows as f64 * part).round().clamp(1.0, rows as f64) as usize;
        let mut shown = best[..high.min(best.len())].to_vec();
        if let Some((_, pinned)) = self.pinned
            && photos.contains(&pinned)
            && !shown.contains(&pinned)
        {
            shown.pop();
            shown.push(pinned);
        }
        shown
    }

    /// Moves everything by so many pixels.
    pub fn pan(&mut self, by: f64) {
        (self.flight, self.glide, self.rest) = (None, 0.0, 0.0);
        self.held = None;
        self.middle = self.beside_time(self.middle, self.zoom, -by);
        self.keep_in_view();
    }

    /// Moves on by itself at a speed, in pixels per second.
    pub fn glide(&mut self, speed: f64) {
        // Further than two screens, no one could follow.
        let most = 6.0 * self.width;
        self.glide = match speed.abs() < self.points(60.0) {
            true => 0.0,
            false => speed.clamp(-most, most),
        };
    }

    /// Where a photo was taken, if that's in view. From now on it's always among
    /// those of its pile that are shown.
    pub fn hold(&mut self, position: u32) -> Option<f64> {
        let photo = *self.times.photos.get(position as usize)?;
        let x = self.x_of(self.times.taken[position as usize] as f64);
        let is_seen = (0.0..self.width).contains(&x);
        is_seen.then(|| {
            self.pinned = Some((photo, position));
            x
        })
    }

    /// What stays where it is when zooming at `x`. A pile can be as wide as a year,
    /// so that's when the photo below the mouse was taken, and not what the mouse
    /// is at. Otherwise, going closer would lose the photo.
    fn fixed(&mut self, x: f64) -> f64 {
        let held = self.held.filter(|(_, at)| *at == x);
        let pointed = || {
            self.pointer.filter(|(at, _)| (at - x).abs() < 1.0)?;
            Some((self.focus?, x))
        };
        self.held = held.or_else(pointed);
        let held = self.held.and_then(|(position, _)| self.hold(position));
        held.unwrap_or(x)
    }

    /// Goes closer by a factor. What's at `x` stays there.
    pub fn zoom_by(&mut self, factor: f64, x: f64) {
        (self.flight, self.glide, self.rest) = (None, 0.0, 0.0);
        let x = self.fixed(x);
        let time = self.time_at(x);
        self.zoom_around(self.zoom * factor, time, x);
    }

    fn zoom_around(&mut self, zoom: f64, time: f64, x: f64) {
        self.whole = false;
        let (widest, closest) = self.zooms();
        self.zoom = zoom.clamp(widest, closest);
        self.middle = self.beside_time(time, self.zoom, self.width / 2.0 - x);
        self.keep_in_view();
    }

    /// The same, but takes a moment.
    pub fn zoom_to(&mut self, factor: f64, x: f64) {
        let now = match &self.flight {
            Some((Flight::Zoom { to, .. }, ..)) => *to,
            _ => self.zoom,
        };
        let (widest, closest) = self.zooms();
        let x = self.fixed(x);
        let flight = Flight::Zoom {
            time: self.time_at(x),
            x: (x, x),
            from: self.zoom,
            to: (now * factor).clamp(widest, closest),
        };
        self.start(flight, 0.22);
    }

    fn start(&mut self, flight: Flight, seconds: f64) {
        self.flight = Some((flight, 0.0, seconds));
        (self.glide, self.whole) = (0.0, false);
    }

    /// Where it's going, or else where it is.
    fn goal(&self) -> Sight {
        match &self.flight {
            Some((Flight::Path { to, .. }, ..)) => *to,
            // The middle is where that goes to.
            Some((Flight::Zoom { time, x, to, .. }, ..)) if x.0 != x.1 => (*time, *to),
            _ => (self.middle, self.zoom),
        }
    }

    fn fly_to(&mut self, to: Sight) {
        self.held = None;
        // As far as that's allowed.
        let from = (self.middle, self.zoom);
        let whole = std::mem::replace(&mut self.whole, false);
        (self.middle, self.zoom) = to;
        self.keep_in_view();
        let to = (self.middle, self.zoom);
        (self.middle, self.zoom, self.whole) = (from.0, from.1, whole);
        if self.skips {
            self.row = self.row_at(from);
            self.slide_to(to);
            return;
        }
        let (_, length) = fly(from, to, self.width, 0.0);
        if length > 1e-6 {
            let seconds = (0.12 + length * 0.09).clamp(0.18, 0.42);
            self.start(Flight::Path { from, to }, seconds);
        }
    }

    /// Goes to another place without gaps. There's no way to say how far that is,
    /// so if it isn't in view, it comes in from just beside that.
    fn slide_to(&mut self, (time, zoom): Sight) {
        let middle = self.width / 2.0;
        let most = 0.7 * self.width;
        let x = middle + (self.x_of(time) - middle).clamp(-most, most);
        let far = (x - middle).abs() / self.width + (zoom / self.zoom).ln().abs();
        if far > 1e-6 {
            let flight = Flight::Zoom {
                time,
                x: (x, middle),
                from: self.zoom,
                to: zoom,
            };
            self.start(flight, (0.18 + 0.1 * far).min(0.42));
        }
    }

    /// Goes to where all from one moment to another is in view.
    pub fn show(&mut self, from: i64, to: i64) {
        for photo in self.between(from, to.saturating_add(1)) {
            // Piles can begin long before their first photo.
            self.include(self.times.taken[photo as usize]);
        }
        if self.skips {
            let photos = self.between(from, to.saturating_add(1));
            let taken = |at: u32| self.times.taken.get(at as usize).copied();
            let (first, last) = (taken(photos.start), taken(photos.end.saturating_sub(1)));
            let (Some(first), Some(last)) = (first, last) else {
                return;
            };
            let (first, last) = (first.min(last), first.max(last));
            let (_, closest) = self.zooms();
            let zoom = self.zoom_for(first, last, self.width * 0.82).min(closest);
            let step = self.fitting_at(zoom);
            let long = self.distance(step, first, last, FURTHEST as f64);
            let start = STEPS[step].around(first).0;
            self.fly_to((self.walk(step, start as f64, long / 2.0), zoom));
            return;
        }
        let span = (to - from).max(SHORTEST / 2) as f64;
        let middle = (from as f64 + to as f64) / 2.0;
        self.fly_to((middle, self.width * 0.82 / span));
    }

    /// Goes to a moment, and gets no closer.
    pub fn go_to(&mut self, time: f64) {
        self.include(time as i64);
        self.fly_to((time, self.goal().1));
    }

    /// Moves on by a part of what's in view. Positive is to the right.
    pub fn turn(&mut self, part: f64) {
        let (middle, zoom) = self.goal();
        self.fly_to((self.beside_time(middle, zoom, part * self.width), zoom));
    }

    /// Shows all of it, or what was there before.
    pub fn show_whole(&mut self) {
        // It may still be on its way there.
        let goal = self.goal();
        let is_whole = goal.1 <= self.zooms().0 * 1.0001;
        match self.before.take().filter(|_| is_whole) {
            Some(before) => self.fly_to(before),
            None => {
                self.before = Some(goal);
                self.fly_to((self.middle, 0.0));
            }
        }
    }

    /// Goes to a photo at once.
    pub fn jump_to(&mut self, position: u32) {
        let Some(last) = self.count().checked_sub(1) else {
            return;
        };
        let time = self.times.taken[position.min(last) as usize];
        self.include(time);
        self.middle = time as f64;
        (self.flight, self.glide, self.held) = (None, 0.0, None);
        // Everything is in view already.
        self.whole = self.zoom <= self.zooms().0 * 1.0001;
        self.keep_in_view();
    }

    /// The same for a place on the overview.
    pub fn scrub(&mut self, x: f64) {
        let (area, Some((from, to))) = (self.overview_area(), self.overview_ends()) else {
            return;
        };
        let part = ((x - area.x) / area.width).clamp(0.0, 1.0);
        let (part, _) = self.in_time(part, 1.0 - part);
        (self.flight, self.glide, self.rest) = (None, 0.0, 0.0);
        self.middle = from as f64 + (to - from) as f64 * part;
        self.keep_in_view();
    }

    /// Makes sure that a photo is in view, and in its pile.
    pub fn reveal(&mut self, position: u32) {
        let Some(&photo) = self.times.photos.get(position as usize) else {
            return;
        };
        self.pinned = Some((photo, position));
        self.include(self.times.taken[position as usize]);
        let (from, to) = self.around(position);
        let (middle, zoom) = self.goal();
        let time = (from + to) as f64 / 2.0;
        let far = match self.skips {
            true => self.row_at((middle, zoom)).far(time),
            false => (time - middle) * zoom,
        };
        let x = self.width / 2.0 + self.way() * far;
        let edge = self.cell().max(self.points(SIDE)).min(self.width / 2.0);
        let inside = x.clamp(edge, self.width - edge);
        if (x - inside).abs() > 0.5 {
            let middle = self.beside_time(time, zoom, self.width / 2.0 - inside);
            self.fly_to((middle, zoom));
        }
    }

    /// The part of time that a photo is in.
    fn around(&self, position: u32) -> (i64, i64) {
        self.step().around(self.times.taken[position as usize])
    }

    /// Ends all movement.
    pub fn land(&mut self) {
        if let Some((flight, ..)) = self.flight.take() {
            self.go_along(&flight, 1.0);
        }
        (self.glide, self.strength, self.extra) = (0.0, 0.0, Rest::default());
        self.appear();
    }

    /// Has everything be there with the next frame, instead of coming in.
    fn appear(&mut self) {
        self.shown.clear();
        self.seen = NOWHERE;
    }

    fn go_along(&mut self, flight: &Flight, part: f64) {
        match *flight {
            Flight::Path { to, .. } if part >= 1.0 => (self.middle, self.zoom) = to,
            Flight::Path { from, to } => {
                (self.middle, self.zoom) = fly(from, to, self.width, part).0;
            }
            Flight::Zoom { time, x, from, to } => {
                let zoom = from * (to / from).powf(part);
                self.zoom_around(zoom, time, x.0 + (x.1 - x.0) * part);
            }
        }
        if part >= 1.0 {
            self.keep_in_view();
        }
    }

    /// Where the mouse is, if it's anywhere here.
    pub fn point(&mut self, at: Option<(f64, f64)>) {
        if self.pointer != at {
            self.held = None;
        }
        self.pointer = at;
        self.find_focus();
    }

    /// The photo below the mouse, by where it would be without the lens. That
    /// moves it, and then another one could be there.
    fn find_focus(&mut self) {
        let before = self.focus.take();
        let Some((x, y)) = self.pointer else { return };
        let (cell, ground) = (self.cell(), self.ground());
        let row = ((ground - y) / cell).floor();
        let mut found = self.shown.values().filter(|one| {
            one.turn == self.turn && one.row == row && (x - self.x_of(one.time)).abs() <= cell / 2.0
        });
        self.focus = found.next().map(|one| one.position).or_else(|| {
            // Above the piles, it's still there.
            let area = self.last_place(before?)?.area;
            area.contains(x, y).then_some(before).flatten()
        });
    }

    /// The photo below the mouse, once the lens has found it.
    pub fn focus(&self) -> Option<u32> {
        self.focus
    }

    /// Moves everything on. Returns whether there's more to come.
    pub fn tick(&mut self, seconds: f64) -> bool {
        let mut moving = false;
        if let Some((flight, done, all)) = self.flight.take() {
            let done = done + seconds / all;
            self.go_along(&flight, smooth(done));
            if done < 1.0 {
                self.flight = Some((flight, done, all));
            }
            (self.rest, moving) = (0.0, true);
        }
        if self.glide != 0.0 {
            let before = self.middle;
            self.middle = self.beside_time(before, self.zoom, -self.glide * seconds);
            self.keep_in_view();
            self.glide *= (-seconds / GLIDE).exp();
            if self.glide.abs() < self.points(12.0) || self.middle == before {
                self.glide = 0.0;
            }
            (self.rest, moving) = (0.0, true);
        }
        self.rest += seconds;
        moving |= self.arrange();

        self.extra.tick(seconds, 0.001);
        let (turn, (from, to)) = (self.turn, self.seen);
        self.shown.retain(|_, one| {
            one.dx.tick(seconds, 0.3);
            one.dy.tick(seconds, 0.3);
            one.there = match one.turn == turn {
                true => (one.there + seconds / COME).min(1.0),
                false => one.there - seconds / GO,
            };
            one.there > 0.0 && (one.turn == turn || (from..to).contains(&one.time))
        });
        self.find_focus();
        let ready = self.rest >= REST;
        let focus = self.focus.is_some() && ready;
        self.aside.0.tick(seconds, 0.3);
        self.aside.1.tick(seconds, 0.3);
        if let Some(to) = self.focus.filter(|_| focus).and_then(|at| self.slot_of(at)) {
            // The middle of a photo, wherever on it the mouse is: that way it's as
            // large as it gets, and stays still.
            match self.strength > 0.0 {
                true => {
                    self.aside.0.far += self.lens.0 - to.0;
                    self.aside.1.far += self.lens.1 - to.1;
                }
                false => self.aside = Default::default(),
            }
            self.lens = to;
        }
        self.strength = match focus {
            true => (self.strength + seconds / FOCUS).min(1.0),
            false => (self.strength - seconds / FOCUS).max(0.0),
        };
        let more = self.tick_popovers(seconds, focus);
        self.place();
        let settling = |one: &Shown| one.there < 1.0 || !one.dx.is_over() || !one.dy.is_over();
        moving
            || more
            || !self.extra.is_over()
            || self.pointer.is_some() && !ready
            || !(self.strength == 0.0 && !focus || self.strength == 1.0 && focus)
            || self.strength > 0.0 && !(self.aside.0.is_over() && self.aside.1.is_over())
            || self.shown.values().any(settling)
    }

    /// Has the photo below the mouse come forward, and others go back.
    fn tick_popovers(&mut self, seconds: f64, focus: bool) -> bool {
        let wanted = self.focus.filter(|_| focus && !self.bends);
        let wanted = wanted
            .and_then(|at| self.times.photos.get(at as usize))
            .copied();
        if let Some(photo) = wanted {
            if !self.popovers.iter().any(|one| one.photo == photo) {
                self.popovers.push(Popover::new(photo));
            }
            self.popovers.sort_by_key(|one| one.photo == photo);
        }
        let mut more = false;
        for one in &mut self.popovers {
            more |= one.tick(seconds, Some(one.photo) == wanted);
        }
        let (shown, turn) = (&self.shown, self.turn);
        let there = |photo| shown.get(&photo).is_some_and(|one| one.turn == turn);
        self.popovers
            .retain(|one| !one.is_gone() && there(one.photo));
        more
    }

    /// The middle of a photo as it would be without the lens.
    fn slot_of(&self, position: u32) -> Option<(f64, f64)> {
        let here = |one: &&Shown| one.turn == self.turn && one.position == position;
        let one = self.shown.values().find(here)?;
        let y = self.ground() - (one.row + 0.5) * self.cell();
        Some((self.x_of(one.time), y))
    }

    /// The lens as it is now.
    fn lens(&self) -> Option<Lens> {
        let (cell, strength) = (self.cell(), smooth(self.strength));
        let more = self.most_larger() - 1.0;
        let at = (
            self.lens.0 + self.aside.0.far,
            self.lens.1 + self.aside.1.far,
        );
        (strength > 0.0 && self.bends).then(|| Lens::over(at, cell, 1.0 + more * strength))
    }

    /// How much larger a photo gets below the mouse.
    fn most_larger(&self) -> f64 {
        (self.points(LARGE) / self.cell()).clamp(1.25, 3.8)
    }

    /// Where a moment is on the ground, as seen through the lens.
    pub fn seen_x(&self, time: f64) -> f64 {
        let x = self.x_of(time);
        self.lens().map_or(x, |lens| lens.see(x, self.ground()).x)
    }

    /// Finds out which photos are in which piles. Returns whether that's new.
    fn arrange(&mut self) -> bool {
        let step = self.fitting();
        if step != self.step {
            let more = (self.size_in(self.step) / self.size_in(step)).ln();
            self.extra.far = (self.extra.far + more).clamp(-1.0, 1.0);
            self.step = step;
            self.rearranged |= self.skips;
        }
        let rearranged = std::mem::take(&mut self.rearranged);
        let mut shown = std::mem::take(&mut self.shown);
        // From further than this, nobody sees where it comes from.
        let furthest = 1.5 * self.width;
        if rearranged {
            for one in shown.values_mut() {
                one.dx.far += one.x - self.x_of(one.time);
            }
        }
        self.turn = self.turn.wrapping_add(1);
        let size = self.cell() * self.extra.far.exp();
        let aside = self.cell();
        let sides = (self.time_at(-aside), self.time_at(self.width + aside));
        let (from, to) = self.in_time(sides.0, sides.1);
        let before = std::mem::replace(&mut self.seen, (from, to));
        let mut changed = rearranged;
        self.piles.clear();
        let Some((first, last)) = self.ends() else {
            self.shown = shown;
            return false;
        };
        let (from, to) = (from.max(first as f64) as i64, to.min(last as f64) as i64);
        let (mut start, mut end) = STEPS[step].around(from);
        while start <= to {
            let photos = self.between(start, end);
            if photos.is_empty() {
                // Goes on with the next photo, however far that is.
                let next = match self.times.oldest_first {
                    true => Some(photos.end),
                    false => photos.start.checked_sub(1),
                };
                let next = next.and_then(|next| self.times.taken.get(next as usize));
                let Some(next) = next else { break };
                (start, end) = STEPS[step].around(*next);
                continue;
            }
            let pile = self.pile(step, start, photos.clone());
            let time = (start as f64 + end as f64) / 2.0;
            // What has just come into view doesn't have to appear.
            let new = !rearranged && (start as f64 >= before.1 || end as f64 <= before.0);
            let x = self.x_of(time);
            for (row, &position) in pile.iter().enumerate() {
                let row = row as f64;
                let photo = self.times.photos[position as usize];
                let shape = self.times.shapes.get(position as usize);
                let one = shown.entry(photo).or_insert_with(|| {
                    changed |= !new;
                    Shown {
                        position,
                        shape: shape.copied().unwrap_or(1.0),
                        time,
                        x,
                        row,
                        dx: Rest::default(),
                        dy: Rest::default(),
                        there: if new { 1.0 } else { 0.0 },
                        turn: 0,
                    }
                });
                one.dx.far += self.x_of(one.time) - x;
                one.dy.far += (row - one.row) * size;
                (one.position, one.time, one.row, one.turn) = (position, time, row, self.turn);
            }
            self.piles.push(Pile {
                from: start,
                to: end,
                photos: photos.len() as u32,
                shown: pile.len() as u32,
                x: 0.0,
                top: 0.0,
                focused: 0.0,
            });
            (start, end) = STEPS[step].around(end);
        }
        for one in shown.values_mut() {
            one.x = self.x_of(one.time);
            if rearranged {
                one.dx.far = one.dx.far.clamp(-furthest, furthest);
            }
        }
        self.shown = shown;
        changed
    }

    /// Finds out where everything is on screen, from back to front.
    fn place(&mut self) {
        let (cell, ground) = (self.cell(), self.ground());
        let size = cell * self.extra.far.exp();
        let (lens, most) = (self.lens(), self.most_larger());
        let see = |x: f64, y: f64| {
            let Some(lens) = &lens else {
                return Seen { x, y, size: 1.0 };
            };
            let seen = lens.see(x, y);
            // The pile stays on the ground, and only grows upwards.
            let lowest = lens.see(x, ground - size / 2.0);
            let below = lowest.y + lowest.size * size / 2.0 - ground;
            Seen {
                y: seen.y - below.max(0.0),
                ..seen
            }
        };
        let focused = |seen: Seen| ((seen.size - 1.0) / (most - 1.0)).clamp(0.0, 1.0);
        let mut placed: Vec<Placed> = Vec::with_capacity(self.shown.len());
        for (&photo, one) in &self.shown {
            let x = self.x_of(one.time) + one.dx.far;
            let y = ground - (one.row + 0.5) * size + one.dy.far;
            let seen = see(x, y);
            let focused = focused(seen);
            // It's cut to a square until it's large.
            let shape = (one.shape as f64).clamp(0.45, 2.2).powf(focused / 2.0);
            let (width, height) = (size * seen.size * shape, size * seen.size / shape);
            let leaving = one.turn != self.turn;
            placed.push(Placed {
                photo,
                position: if leaving { u32::MAX } else { one.position },
                area: Area {
                    x: seen.x - width / 2.0,
                    // Photos stand on each other, whatever shape they are.
                    y: seen.y + seen.size * size / 2.0 - height,
                    width,
                    height,
                },
                shape: one.shape,
                alpha: smooth(one.there),
                focused,
                depth: Depth::Pile,
            });
        }
        // What's below the mouse is never cut off.
        let mut shift = (0.0, 0.0);
        if let Some(Placed { area, .. }) = placed.iter().find(|p| Some(p.position) == self.focus) {
            let edge = self.points(6.0);
            let inside = |at: f64, size: f64, room: f64| {
                let most = (room - edge - size).max(edge);
                at.clamp(edge, most) - at
            };
            shift = (
                inside(area.x, area.width, self.width),
                inside(area.y, area.height, ground),
            );
        }
        for one in &mut placed {
            one.area.x += shift.0 * one.focused;
            let lowest = (ground - one.area.height).max(one.area.y);
            one.area.y = (one.area.y + shift.1 * one.focused).min(lowest);
        }
        // The largest covers the others.
        let leaving = |p: &Placed| p.position != u32::MAX;
        placed.sort_unstable_by(|a, b| {
            let size = a.focused.total_cmp(&b.focused);
            (leaving(a).cmp(&leaving(b)))
                .then(size)
                .then(a.photo.cmp(&b.photo))
        });
        self.placed = placed;
        let mut piles = std::mem::take(&mut self.piles);
        for pile in &mut piles {
            let x = self.x_of((pile.from as f64 + pile.to as f64) / 2.0);
            let seen = see(x, ground - (pile.shown as f64 - 0.5) * size);
            pile.focused = focused(seen);
            (pile.x, pile.top) = (seen.x, seen.y - seen.size * size / 2.0);
        }
        self.piles = piles;
        self.place_popovers(size);
    }

    /// Puts photos that came forward on top of everything.
    fn place_popovers(&mut self, size: f64) {
        let ground = self.ground();
        let edge = self.points(6.0);
        let large = self.points(popover::LARGE).max(size * 1.4);
        for one in &self.popovers {
            let Some(shown) = self.shown.get(&one.photo) else {
                continue;
            };
            let out = one.out();
            let shape = |shape: f32| (shape as f64).clamp(0.45, 2.2);
            let slot = Area {
                x: self.x_of(shown.time) + shown.dx.far - size / 2.0,
                y: ground - (shown.row + 1.0) * size + shown.dy.far,
                width: size,
                height: size,
            };
            let mut front = popover::front(slot, shape(shown.shape), large, out);
            // It's never cut off.
            let most = (self.width - edge - front.width).max(edge);
            front.x += (front.x.clamp(edge, most) - front.x) * out.min(1.0);
            let lowest = (ground - front.height).max(edge);
            front.y = front.y.max(edge.min(slot.y)).min(lowest);

            let fan = one.others_out();
            let [before, after] = match fan > 0.0 {
                true => popover::others(&self.times.taken, shown.position),
                false => Default::default(),
            };
            let shape_of = |at: &u32| {
                let one = self.times.shapes.get(*at as usize);
                shape(one.copied().unwrap_or(1.0))
            };
            // Those furthest away are behind the others.
            for (side, all) in [(-1.0, before), (1.0, after)] {
                let shapes: Vec<f64> = all.iter().map(shape_of).collect();
                let areas = popover::behind(front, side, &shapes, fan);
                for (i, (&position, area)) in all.iter().zip(areas).enumerate().rev() {
                    let at = position as usize;
                    self.placed.push(Placed {
                        photo: self.times.photos[at],
                        position,
                        area,
                        shape: self.times.shapes.get(at).copied().unwrap_or(1.0),
                        alpha: (fan * 2.0).min(1.0),
                        focused: (fan * (0.9 - 0.2 * i as f64)).clamp(0.0, 1.0),
                        depth: Depth::Behind,
                    });
                }
            }
            self.placed.push(Placed {
                photo: one.photo,
                position: shown.position,
                area: front,
                shape: shown.shape,
                alpha: 1.0,
                focused: out.clamp(0.0, 1.0),
                depth: Depth::Front,
            });
            // Numbers above piles don't go across it.
            let reach = front.width / 2.0 + self.points(24.0);
            for pile in &mut self.piles {
                let beside = (pile.x - front.middle().0).abs() < reach;
                let above =
                    pile.top < front.y - edge || pile.top > front.y + front.height + edge * 4.0;
                if beside && !above {
                    pile.focused = pile.focused.max(out);
                }
            }
        }
    }

    /// Where a photo is that's on screen, and in front if it came forward.
    fn last_place(&self, position: u32) -> Option<&Placed> {
        let is_it = |p: &&Placed| p.position == position && p.depth != Depth::Behind;
        self.placed.iter().rev().find(is_it)
    }

    /// What's on screen, from back to front.
    pub fn placed(&self) -> &[Placed] {
        &self.placed
    }

    /// The piles, from the oldest on.
    pub fn piles(&self) -> &[Pile] {
        &self.piles
    }

    /// Whether the lens is there, or was a moment ago.
    pub fn is_focusing(&self) -> bool {
        self.strength > 0.0 || !self.popovers.is_empty()
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<u32> {
        let here = |p: &&Placed| p.position != u32::MAX && p.area.contains(x, y);
        let hit = || self.placed.iter().rev().find(here).map(|p| p.position);
        self.focus.filter(|_| self.strength > 0.0).or_else(hit)
    }

    /// Where a photo is, or would be if there was room.
    pub fn place_of(&self, position: u32) -> Area {
        let gap = gap(self.cell());
        if let Some(placed) = self.last_place(position) {
            return Area {
                width: placed.area.width - gap,
                height: placed.area.height - gap,
                ..placed.area
            };
        }
        let (from, to) = self.around(position);
        let pile = self.pile(self.fitting(), from, self.between(from, to));
        let row = pile.iter().position(|p| *p == position);
        let row = row.unwrap_or(pile.len()) as f64;
        let cell = self.cell();
        Area {
            x: self.x_of((from as f64 + to as f64) / 2.0) - cell / 2.0,
            y: self.ground() - (row + 1.0) * cell,
            width: cell - gap,
            height: cell - gap,
        }
    }

    /// The photo that says best where this is.
    pub fn center(&self) -> u32 {
        let (from, to) = self.span();
        if let Some((_, pinned)) = self.pinned
            && (from..to).contains(&(self.times.taken[pinned as usize] as f64))
        {
            return pinned;
        }
        let taken = &self.times.taken;
        let after = taken.partition_point(|time| match self.times.oldest_first {
            true => (*time as f64) < self.middle,
            false => *time as f64 > self.middle,
        });
        let far = |at: usize| (taken[at] as f64 - self.middle).abs();
        let last = taken.len().saturating_sub(1);
        match after {
            0 => 0,
            at if at > last || far(at - 1) < far(at) => at as u32 - 1,
            at => at as u32,
        }
    }

    /// The photo next to another one, in its pile or in the next. The same one if
    /// there is none.
    pub fn beside(&self, position: u32, way: Way) -> u32 {
        let step = self.fitting();
        let (from, to) = self.around(position);
        let here = self.between(from, to);
        let pile = self.pile(step, from, here.clone());
        let row = pile.iter().position(|p| *p == position).unwrap_or(0);
        let other = match way {
            Way::Up => return pile[(row + 1).min(pile.len() - 1)],
            Way::Down => return pile[row.saturating_sub(1)],
            Way::Back => here.start.checked_sub(1),
            Way::On => Some(here.end).filter(|at| *at < self.count()),
        };
        let Some(other) = other else { return position };
        let (from, to) = self.around(other);
        let pile = self.pile(step, from, self.between(from, to));
        pile[row.min(pile.len() - 1)]
    }

    /// The photos to the left and to the right of what's in view, if there is none
    /// in it.
    pub fn nearest_outside(&self) -> Option<(Option<u32>, Option<u32>)> {
        let (from, to) = self.span();
        if self.count() == 0
            || self.skips
            || self
                .piles
                .iter()
                .any(|p| p.to as f64 > from && (p.from as f64) < to)
        {
            return None;
        }
        let after = match self.times.oldest_first {
            true => self.between(i64::MIN, from as i64).end,
            false => self.between(i64::MIN, from as i64).start,
        };
        let left = after.checked_sub(1);
        Some((left, Some(after).filter(|at| *at < self.count())))
    }

    /// Where all of the timeline is shown at once.
    pub fn overview_area(&self) -> Area {
        let side = |strays: u32| self.points(12.0 + if strays > 0 { BUTTON } else { 0.0 });
        let (older, newer, _) = self.strays();
        let (left, right) = self.in_time(older, newer);
        let (left, right) = (side(left), side(right));
        Area {
            x: left,
            y: self.height - self.covered - self.points(OVERVIEW),
            width: (self.width - left - right).max(1.0),
            height: self.points(OVERVIEW),
        }
    }

    /// Where a moment is on it.
    pub fn overview_x(&self, time: f64) -> f64 {
        let area = self.overview_area();
        let (from, to) = self.overview_ends().unwrap_or_default();
        let part = ((time - from as f64) / (to - from).max(1) as f64).clamp(0.0, 1.0);
        area.x + area.width * self.in_time(part, 1.0 - part).0
    }

    /// How many photos there are all along it, from 0 to 1.
    pub fn overview(&mut self) -> &[f32] {
        if self.overview.is_empty()
            && let Some((from, to)) = self.overview_ends()
        {
            let bars = (self.overview_area().width / self.points(3.0)).max(1.0) as usize;
            let at = |bar: usize| from + ((to + 1 - from) as f64 * bar as f64 / bars as f64) as i64;
            let count = |bar: usize| self.between(at(bar), at(bar + 1)).len() as f32;
            let counts: Vec<f32> = (0..bars).map(|bar| count(bar).sqrt()).collect();
            let most = counts.iter().copied().fold(1.0, f32::max);
            self.overview = counts.into_iter().map(|count| count / most).collect();
            if !self.times.oldest_first {
                self.overview.reverse();
            }
        }
        &self.overview
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::DAY;
    use std::collections::HashSet;

    const WIDTH: f64 = 2800.0;
    const HEIGHT: f64 = 1700.0;
    const HOUR: i64 = 3_600_000;

    fn random() -> impl FnMut(u32) -> u32 {
        let mut seed = 5u32;
        move |n| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        }
    }

    /// Years with trips, single photos and long pauses.
    fn life(count: u32) -> Times {
        let mut random = random();
        let mut at = 1_700_000_000_000i64;
        let mut taken = Vec::new();
        while (taken.len() as u32) < count {
            at -= random(9) as i64 * DAY + random(20) as i64 * HOUR;
            let photos = match random(12) {
                0 => 900,
                1 | 2 => 90,
                _ => 5,
            };
            for _ in 0..photos {
                at -= random(200_000) as i64;
                taken.push(at);
            }
        }
        taken.truncate(count as usize);
        Times {
            oldest_first: false,
            photos: (0..count).map(|i| i * 7 + 3).collect(),
            worth: (0..count).map(|i| i.wrapping_mul(0x9E37_79B9)).collect(),
            shapes: (0..count)
                .map(|i| [1.5, 0.667, 4.0][i as usize % 3])
                .collect(),
            taken: taken.into(),
        }
    }

    fn timeline(times: Times) -> Timeline {
        let mut timeline = Timeline::new();
        timeline.resize(WIDTH, HEIGHT, 2.0);
        timeline.relist(times, false);
        settle(&mut timeline);
        timeline
    }

    fn settle(timeline: &mut Timeline) -> usize {
        let mut frames = 1;
        while timeline.tick(1.0 / 120.0) {
            frames += 1;
            assert!(frames < 400, "never comes to rest");
        }
        frames
    }

    /// Every photo is in a pile of its own time, and none covers another.
    fn check(t: &Timeline) {
        let (cell, ground) = (t.cell(), t.ground());
        assert!(cell >= 92.0 - 1e-6, "{cell}");
        let step = t.step();
        let mut places: HashMap<i64, Vec<(f64, u32)>> = HashMap::new();
        for placed in t.placed() {
            let time = t.times.taken[placed.position as usize];
            assert_eq!(t.times.photos[placed.position as usize], placed.photo);
            let (from, to) = step.around(time);
            let x = t.x_of((from as f64 + to as f64) / 2.0);
            assert!((placed.area.x + cell / 2.0 - x).abs() < 0.01);
            assert!((placed.area.width - cell).abs() < 0.01 && placed.alpha == 1.0);
            assert!(placed.area.y > -1.0);
            let row = (ground - placed.area.y) / cell - 1.0;
            assert!((row - row.round()).abs() < 0.001);
            places.entry(from).or_default().push((row, placed.position));
        }
        let mut last = None;
        for pile in t.piles() {
            let before = last.replace(pile.x).map(|last| (pile.x - last) * t.way());
            assert!(before.is_none_or(|far| far >= cell - 0.01), "piles overlap");
            let mut rows = places.remove(&pile.from).unwrap();
            rows.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert_eq!(rows.len() as u32, pile.shown);
            assert_eq!(pile.photos, t.between(pile.from, pile.to).len() as u32);
            let worth: Vec<u32> = rows.iter().map(|r| t.times.worth[r.1 as usize]).collect();
            assert!(worth.is_sorted_by(|a, b| a > b), "not the best first");
            for (i, (row, _)) in rows.iter().enumerate() {
                assert!((row - i as f64).abs() < 0.001, "a hole in a pile");
            }
        }
        assert!(places.is_empty());
    }

    #[test]
    fn going_closer_shows_more_until_all_are_there() {
        let mut t = timeline(life(60_000));
        assert!(t.is_whole());
        let x = 1100.0;
        // At a moment with photos.
        let held = t.times.taken[30_000] as f64;
        let mut parts = Vec::new();
        let mut steps = HashSet::new();
        while t.zoom() < t.zooms().1 * 0.999 {
            t.zoom_by(1.07, x);
            t.pan(x - t.x_of(held));
            let time = t.time_at(x);
            t.zoom_by(1.01, x);
            let away = (t.time_at(x) - time).abs() * t.zoom();
            // At the ends it can't be held.
            assert!(away < 1.0 || parts.len() < 12, "moved by {away} pixels");
            settle(&mut t);
            check(&t);
            steps.insert(t.fitting());
            let (seen, all) = t.piles().iter().fold((0, 0), |(seen, all), pile| {
                (seen + pile.shown, all + pile.photos)
            });
            parts.push(seen as f64 / all.max(1) as f64);
            assert!(seen < 700, "{seen} is too many to look at");
        }
        assert!(steps.len() > 18, "{}", steps.len());
        assert!(parts[0] < 0.02, "{}", parts[0]);
        assert_eq!(*parts.last().unwrap(), 1.0);
        // And back to all of it.
        t.zoom_by(1e-12, x);
        assert!(t.is_whole());
        settle(&mut t);
        check(&t);
    }

    #[test]
    fn the_best_photo_is_always_there() {
        let mut times = life(20_000);
        let mut worth = times.worth.to_vec();
        worth.iter_mut().for_each(|worth| *worth /= 2);
        worth[9_000] = u32::MAX;
        times.worth = worth.into();
        let mut t = timeline(times);
        let lowest = |t: &Timeline| {
            let mut here = t.placed().iter().filter(|p| p.position == 9_000);
            here.next().map(|p| (t.ground() - p.area.y) / t.cell())
        };
        assert!((lowest(&t).unwrap() - 1.0).abs() < 0.001);
        let time = t.times.taken[9_000] as f64;
        for _ in 0..60 {
            t.zoom_by(1.4, t.x_of(time));
            settle(&mut t);
            assert!((lowest(&t).unwrap() - 1.0).abs() < 0.001);
        }
    }

    #[test]
    fn nothing_jumps_while_zooming() {
        let mut t = timeline(life(60_000));
        t.jump_to(20_000);
        t.zoom_by(3.0, 1400.0);
        settle(&mut t);
        let mut steps = HashSet::new();
        for frame in 0..900 {
            let before: HashMap<u32, Placed> = t.placed().iter().map(|p| (p.photo, *p)).collect();
            let zoom = t.zoom();
            t.zoom_by(
                if frame % 300 < 200 {
                    1.012
                } else {
                    1.0 / 1.012
                },
                1400.0,
            );
            let grown = t.zoom() / zoom;
            t.tick(1.0 / 120.0);
            steps.insert(t.fitting());
            for placed in t.placed() {
                let middle = |p: &Placed| p.area.middle();
                match before.get(&placed.photo) {
                    None => assert!(
                        placed.alpha < 0.05
                            || middle(placed).0 < 120.0
                            || middle(placed).0 > WIDTH - 120.0
                    ),
                    Some(before) => {
                        // Apart from what zooming itself does.
                        let x = 1400.0 + (middle(before).0 - 1400.0) * grown;
                        let (dx, dy) = (middle(placed).0 - x, middle(placed).1 - middle(before).1);
                        assert!(dx.hypot(dy) < 130.0, "{dx} {dy}");
                        assert!((placed.area.width / before.area.width).ln().abs() < 0.12);
                    }
                }
            }
        }
        assert!(steps.len() > 3);
    }

    #[test]
    fn going_closer_to_a_photo_ends_at_that_photo() {
        let mut t = timeline(life(60_000));
        settle(&mut t);
        let far = t.zoom();
        let slots: Vec<Placed> = t.placed().to_vec();
        let mut piles = HashSet::new();
        for one in slots.iter().step_by(slots.len() / 40) {
            let (x, y) = one.area.middle();
            t.point(Some((x, y)));
            settle(&mut t);
            let taken = t.times.taken[one.position as usize] as f64;
            let at = t.x_of(taken);
            for _ in 0..240 {
                t.zoom_by(1.06, x);
                t.tick(1.0 / 120.0);
                assert!((t.x_of(taken) - at).abs() < 1.0);
                let there = t.placed().iter().find(|p| p.position == one.position);
                assert!(there.is_some(), "lost at {}", t.zoom() / far);
            }
            settle(&mut t);
            assert!((t.x_of(taken) - t.x_of(taken - 1e4)).abs() > 100.0);
            let place = t.placed().iter().find(|p| p.position == one.position);
            assert!((place.unwrap().area.middle().0 - x).abs() < 1.2 * t.cell());
            piles.insert((at / t.cell()) as i64);
            // And out again, with the mouse moved a bit.
            t.point(Some((x + 2.0, y)));
            t.zoom_by(1e-9, x + 2.0);
            settle(&mut t);
            assert_eq!(t.zoom(), far);
        }
        assert!(piles.len() > 8);
        // The same for one that isn't below the mouse.
        t.point(None);
        let last = t.placed().last().unwrap().position;
        let x = t.hold(last).unwrap();
        t.zoom_to(1e9, x);
        settle(&mut t);
        assert!((t.hold(last).unwrap() - x).abs() < 1.0);
        assert!(t.placed().iter().any(|p| p.position == last));
        assert_eq!(t.hold(if last == 0 { 59_999 } else { 0 }), None);
    }

    #[test]
    fn a_few_photos_that_are_far_away_do_not_take_all_the_room() {
        // Days before the first and after the last of some years.
        const YEAR: i64 = 365;
        let add = |before: &[i64], after: &[i64]| {
            let times = life(20_000);
            let (first, last) = (times.taken[19_999], times.taken[0]);
            let after = after.iter().map(|days| last + days * DAY);
            let before = before.iter().map(|days| first - days * DAY);
            let taken: Arc<[i64]> = after
                .chain(times.taken.iter().copied())
                .chain(before)
                .collect();
            let photos = (0..taken.len() as u32).collect();
            let (worth, shapes) = (Arc::default(), Arc::default());
            let times = Times {
                oldest_first: false,
                photos,
                worth,
                shapes,
                taken,
            };
            (timeline(times), (first, last))
        };
        // Someone's camera had no clock.
        let (mut t, main) = add(&[9 * YEAR, 12 * YEAR, 12 * YEAR, 40 * YEAR], &[14 * YEAR]);
        assert_eq!((t.strays(), t.ends()), ((4, 1, false), Some(main)));
        assert!(t.is_whole() && t.overview_area().x > 170.0);
        let (count, near) = (t.count(), t.zoom());
        let full = (main.0 - 40 * YEAR * DAY, main.1 + 14 * YEAR * DAY);
        // They're one click away, and gone again with another.
        t.show_strays(true);
        settle(&mut t);
        assert!(t.is_whole() && t.ends() == Some(full) && t.zoom() < near / 2.0);
        assert!(t.placed().iter().any(|p| p.position == count - 1));
        t.show_strays(false);
        settle(&mut t);
        assert!(t.is_whole() && t.ends() == Some(main) && t.zoom() == near);
        // Going to one brings all of them back, in whichever way.
        let ways: [fn(&mut Timeline, u32, i64); 4] = [
            |t, last, _| t.reveal(last),
            |t, last, _| t.jump_to(last),
            |t, _, time| t.go_to(time as f64),
            |t, _, time| t.show(time - 5, time + 5),
        ];
        for go in ways {
            go(&mut t, count - 1, full.0);
            settle(&mut t);
            assert_eq!(t.strays(), (4, 1, true));
            assert!(t.placed().iter().any(|p| p.position == count - 1));
            t.show_strays(false);
            settle(&mut t);
        }
        // So does going there by keys.
        assert_eq!(t.beside(count - 5, Way::On), count - 4);

        // Not if it saves little, or if they aren't so few.
        for (before, after) in [
            (vec![], vec![40]),
            (vec![12 * YEAR; 21], vec![]),
            (vec![], vec![]),
        ] {
            let (t, _) = add(&before, &after);
            assert_eq!(t.strays(), (0, 0, false), "{before:?} {after:?}");
        }
    }

    #[test]
    fn the_mouse_makes_a_photo_larger_without_losing_it() {
        let mut t = timeline(life(60_000));
        t.jump_to(20_000);
        t.zoom_by(30.0, 1400.0);
        settle(&mut t);
        let slots: Vec<Placed> = t.placed().to_vec();
        let cell = t.cell();
        for one in slots
            .iter()
            .filter(|p| p.area.x > 0.0 && p.area.x < WIDTH - cell)
        {
            let (x, y) = one.area.middle();
            t.point(Some((x, y)));
            settle(&mut t);
            assert_eq!(
                (t.focus(), t.hit(x, y)),
                (Some(one.position), Some(one.position))
            );
            let large = t.placed().last().unwrap();
            assert_eq!(large.position, one.position);
            assert!(large.focused > 0.99);
            let (area, more) = (large.area, (2.0 * LARGE / cell).clamp(1.7, 3.8));
            let square = (area.width * area.height).sqrt();
            assert!((square / cell - more).abs() < 0.05, "{square}");
            let shape = (one.shape as f64).clamp(0.45, 2.2);
            assert!((area.width / area.height / shape - 1.0).abs() < 0.02);
            assert!(area.x >= 0.0 && area.x + area.width <= WIDTH);
            assert!(area.y >= 0.0 && area.y + area.height <= t.ground() + 1.0);
            // All others are still there, on the ground.
            assert_eq!(t.placed().len(), slots.len());
            for placed in t.placed() {
                assert!(placed.area.y + placed.area.height < t.ground() + 2.0);
                // Making room for it doesn't make them much smaller.
                assert!(placed.area.width.max(placed.area.height) > cell * 0.85);
            }
            // It stays still while the mouse moves on it.
            let (width, height) = (one.area.width * 0.48, one.area.height * 0.48);
            for (right, down) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let (x, y) = (x + right * width, y + down * height);
                t.point(Some((x, y)));
                assert!(!t.tick(0.008));
                assert_eq!(t.placed().last().unwrap().area, area);
                assert_eq!(t.hit(x, y), Some(one.position));
            }
        }
        t.point(None);
        settle(&mut t);
        check(&t);
    }

    #[test]
    fn a_photo_can_come_forward_by_itself() {
        let mut t = timeline(life(60_000));
        t.bend(false);
        t.jump_to(20_000);
        t.zoom_by(30.0, 1400.0);
        settle(&mut t);
        let flat: Vec<Placed> = t.placed().to_vec();
        let mut with_others = 0;
        for one in &flat {
            let (x, y) = one.area.middle();
            if !(0.0..WIDTH).contains(&x) {
                continue;
            }
            t.point(Some((x, y)));
            settle(&mut t);
            assert_eq!(t.hit(x, y), Some(one.position));
            // Everything is where it was.
            for (was, is) in flat.iter().zip(t.placed()) {
                assert_eq!((was.photo, was.area), (is.photo, is.area));
            }
            let over = &t.placed()[flat.len()..];
            let (front, behind) = over.split_last().unwrap();
            assert_eq!((front.photo, front.depth), (one.photo, Depth::Front));
            let area = front.area;
            let size = (area.width * area.height).sqrt();
            assert!((size - 2.0 * popover::LARGE).abs() < 1.0, "{size}");
            assert!(area.x >= 0.0 && area.x + area.width <= WIDTH);
            assert!(area.y >= 0.0 && area.y + area.height <= t.ground() + 1.0);
            assert_eq!(t.place_of(one.position).x, area.x);
            for other in behind {
                assert_eq!(other.depth, Depth::Behind);
                let time = |p: &Placed| t.times.taken[p.position as usize];
                assert!((time(other) - time(front)).abs() <= 600_000);
                let is_right = other.area.middle().0 > area.middle().0;
                assert_eq!(is_right, other.position > front.position);
            }
            with_others += !behind.is_empty() as u32;
        }
        assert!(with_others > 3, "{with_others}");
        // From one to the next, both are there for a moment. The new one is on top.
        t.tick(0.008);
        let (x, y) = flat[flat.len() / 2].area.middle();
        t.point(Some((x, y)));
        t.tick(0.008);
        t.tick(0.008);
        assert_eq!(t.placed().last().unwrap().photo, flat[flat.len() / 2].photo);
        t.point(None);
        settle(&mut t);
        assert!(t.placed().len() == flat.len() && !t.is_focusing());
        check(&t);
    }

    #[test]
    fn it_can_go_the_other_way() {
        fn back<T: Copy>(all: &Arc<[T]>) -> Arc<[T]> {
            all.iter().rev().copied().collect()
        }
        let times = life(60_000);
        let mut a = timeline(times.clone());
        let mut b = timeline(Times {
            photos: back(&times.photos),
            taken: back(&times.taken),
            worth: back(&times.worth),
            shapes: back(&times.shapes),
            oldest_first: true,
        });
        let same = |a: &mut Timeline, b: &mut Timeline| {
            settle(a);
            settle(b);
            let last = a.count() - 1;
            assert_eq!(a.placed().len(), b.placed().len());
            for (one, other) in a.placed().iter().zip(b.placed()) {
                assert_eq!(
                    (one.photo, one.position),
                    (other.photo, last - other.position)
                );
                let far = WIDTH - other.area.middle().0 - one.area.middle().0;
                assert!(far.abs() < 0.5 && (one.area.y - other.area.y).abs() < 0.5);
            }
            assert_eq!(a.span().0 as i64 / 100, b.span().0 as i64 / 100);
            assert_eq!(a.center(), last - b.center());
            assert_eq!(a.ends(), b.ends());
            let far = WIDTH - a.overview_x(a.middle) - b.overview_x(b.middle);
            assert!(far.abs() < 0.5, "{far}");
        };
        same(&mut a, &mut b);
        a.jump_to(20_000);
        b.jump_to(39_999);
        for (factor, x) in [(30.0, 1400.0), (0.4, 300.0), (3.0, 2500.0), (0.5, 900.0)] {
            a.zoom_by(factor, x);
            b.zoom_by(factor, WIDTH - x);
            same(&mut a, &mut b);
            a.pan(200.0);
            b.pan(-200.0);
            a.point(Some((x, 1500.0)));
            b.point(Some((WIDTH - x, 1500.0)));
            same(&mut a, &mut b);
            a.point(None);
            b.point(None);
            a.turn(0.8);
            b.turn(-0.8);
            same(&mut a, &mut b);
            assert_eq!(
                a.beside(a.center(), Way::On),
                59_999 - b.beside(b.center(), Way::Back)
            );
        }
        a.scrub(700.0);
        b.scrub(WIDTH - 700.0);
        a.reveal(1234);
        b.reveal(59_999 - 1234);
        same(&mut a, &mut b);
        let mut other = b.overview().to_vec();
        other.reverse();
        assert_eq!(a.overview(), other);
    }

    #[test]
    fn it_goes_where_it_should() {
        let mut t = timeline(life(60_000));
        let taken = t.times.taken.clone();
        let (from, to) = (taken[30_400], taken[30_000]);
        t.show(from, to);
        let frames = settle(&mut t);
        assert!((25..110).contains(&frames), "{frames}");
        // The newest is on the left.
        assert!(t.x_of(to as f64) > 100.0 && t.x_of(from as f64) < WIDTH - 100.0);
        assert!(t.x_of(from as f64) - t.x_of(to as f64) > WIDTH * 0.75);
        check(&t);
        // All of it, and back.
        let before = (t.middle, t.zoom);
        t.show_whole();
        settle(&mut t);
        assert!(t.is_whole());
        t.show_whole();
        settle(&mut t);
        assert!((t.middle - before.0).abs() * t.zoom < 1.0 && t.zoom == before.1);
        // Also without waiting for that.
        for _ in 0..5 {
            t.show_whole();
            t.tick(0.1);
        }
        settle(&mut t);
        assert!(t.is_whole());
        t.show_whole();
        settle(&mut t);
        assert!((t.middle - before.0).abs() * t.zoom < 1.0 && t.zoom == before.1);
        // It can't get beyond the ends.
        t.turn(1e6);
        settle(&mut t);
        assert!((t.x_of(taken[59_999] as f64) - (WIDTH - t.side())).abs() < 1.0);
        let last = t.piles()[0].x;
        assert!(t.side() > 200.0 && last + t.cell() / 2.0 < WIDTH, "{last}");
        t.pan(1e12);
        settle(&mut t);
        assert!((t.x_of(taken[0] as f64) - t.side()).abs() < 1.0);
        // Letting go, it comes to rest further on.
        let before = t.middle;
        t.glide(-4000.0);
        let frames = settle(&mut t);
        assert!(t.middle < before && frames > 40);
        t.zoom_to(2.0, 700.0);
        let (time, zoom) = (t.time_at(700.0), t.zoom);
        settle(&mut t);
        assert!((t.zoom / zoom - 2.0).abs() < 1e-9);
        assert!((t.x_of(time) - 700.0).abs() < 1.0);
    }

    #[test]
    fn keys_reach_every_pile() {
        let mut t = timeline(life(5_000));
        t.jump_to(2_000);
        t.zoom_by(40.0, 1400.0);
        settle(&mut t);
        let mut at = 4_999;
        t.reveal(at);
        settle(&mut t);
        let mut seen = HashSet::new();
        loop {
            let placed = t.placed().iter().find(|p| p.position == at);
            let area = placed.expect("it's in view").area;
            assert!(area.x >= 0.0 && area.x + area.width <= WIDTH);
            assert_eq!(t.place_of(at).x, area.x);
            let (from, _) = t.around(at);
            assert!(seen.insert(from));
            assert_eq!(t.around(t.beside(at, Way::Up)).0, from);
            assert_eq!(t.around(t.beside(at, Way::Down)).0, from);
            let next = t.beside(at, Way::Back);
            if next == at {
                break;
            }
            assert!(next < at);
            let back = t.beside(next, Way::On);
            assert_eq!(t.around(back).0, from);
            at = next;
            t.reveal(at);
            settle(&mut t);
        }
        let all: HashSet<i64> = t
            .times
            .taken
            .iter()
            .map(|at| t.step().around(*at).0)
            .collect();
        assert_eq!(seen.len(), all.len());
        // Up to the top of a pile, and down again.
        let top = (0..99).fold(at, |at, _| t.beside(at, Way::Up));
        assert_eq!(t.beside(top, Way::Up), top);
        assert_eq!((0..99).fold(top, |at, _| t.beside(at, Way::Down)), {
            let (from, to) = t.around(at);
            t.pile(t.fitting(), from, t.between(from, to))[0]
        });
    }

    #[test]
    fn a_photo_that_is_not_among_the_best_can_be_shown() {
        let mut t = timeline(life(60_000));
        let hidden = (20_000..).find(|p| t.placed().iter().all(|q| q.position != *p));
        let hidden = hidden.unwrap();
        // It would be on top.
        let place = t.place_of(hidden);
        assert!(place.y + place.height < t.ground() && place.width > 80.0);
        t.reveal(hidden);
        settle(&mut t);
        let placed = t.placed().iter().find(|p| p.position == hidden).unwrap();
        assert!((placed.area.x - t.place_of(hidden).x).abs() < 0.01);
        assert_eq!(t.center(), hidden);
        // Also when the list changes.
        let mut times = life(60_000);
        times.photos = times.photos[100..].into();
        times.taken = times.taken[100..].into();
        times.worth = times.worth[100..].into();
        times.shapes = times.shapes[100..].into();
        t.relist(times, true);
        settle(&mut t);
        assert!(t.placed().iter().any(|p| p.position == hidden - 100));
    }

    #[test]
    fn a_changed_list_stays_where_it_is() {
        let mut t = timeline(life(60_000));
        t.jump_to(30_000);
        t.zoom_by(25.0, 1000.0);
        settle(&mut t);
        let before = (t.middle, t.zoom, t.center());
        let mut times = life(60_000);
        times.photos = times.photos[500..].into();
        times.taken = times.taken[500..].into();
        (times.worth, times.shapes) = Default::default();
        t.relist(times.clone(), true);
        settle(&mut t);
        assert_eq!((t.middle, t.zoom, t.center() + 500), before);
        t.relist(times, false);
        assert!(t.is_whole());
    }

    #[test]
    fn where_nothing_is_it_says_what_is_near() {
        let day = |day: i64| day * DAY + 12 * HOUR;
        let times = Times {
            photos: Arc::new([4, 3, 2, 1]),
            taken: Arc::new([day(9000), day(8000), day(8000), day(10)]),
            ..Times::default()
        };
        let mut t = timeline(times);
        assert_eq!(t.nearest_outside(), None);
        t.zoom_by(200.0, t.x_of(day(8500) as f64));
        settle(&mut t);
        assert!(t.placed().is_empty());
        assert_eq!(t.nearest_outside(), Some((Some(0), Some(1))));
        assert_eq!(
            (t.overview()[0] > 0.0, t.overview().last()),
            (true, Some(&0.70710677))
        );
    }

    #[test]
    fn few_photos_and_none_work() {
        for count in [0, 1, 2, 5] {
            for taken in [&[7_000_000_000][..], &[]] {
                let times = Times {
                    photos: (0..count).collect(),
                    taken: taken
                        .repeat(if taken.is_empty() { 0 } else { count as usize })
                        .into(),
                    ..Times::default()
                };
                let mut t = timeline(times);
                assert_eq!(t.placed().len() as u32, count);
                for skips in [false, true, false] {
                    t.skip_gaps(skips);
                    t.zoom_by(9.0, 300.0);
                    t.pan(-900.0);
                    t.jump_to(3);
                    t.reveal(count.saturating_sub(1));
                    t.point(Some((1400.0, 1300.0)));
                    t.show_whole();
                    t.turn(-0.8);
                    settle(&mut t);
                    assert_eq!(t.placed().len() as u32, count);
                }
                assert!(t.center() < count.max(1));
                if count > 0 {
                    assert_eq!(t.beside(0, Way::On), 0);
                }
            }
        }
        // A window without any room.
        let mut t = timeline(life(900));
        for skips in [false, true] {
            t.skip_gaps(skips);
            for (width, height) in [(1.0, 1.0), (300.0, 90.0), (WIDTH, HEIGHT)] {
                t.resize(width, height, 2.0);
                settle(&mut t);
            }
            check(&t);
        }
    }

    /// Without gaps, there's a pile next to every other, whatever the time between.
    #[test]
    fn gaps_can_be_left_out() {
        // A trip now and then says it best: most of the time, nothing happens.
        let mut random = random();
        let mut times = life(6_000);
        let mut at = times.taken[0];
        let trips = (0..12).flat_map(|_| {
            at -= (300 + random(300) as i64) * DAY;
            let photo = |_| {
                at -= random(1_800_000) as i64;
                at
            };
            (0..500).map(photo).collect::<Vec<i64>>()
        });
        times.taken = trips.collect();
        let mut t = timeline(times);
        let with = t.placed().len();
        t.skip_gaps(true);
        settle(&mut t);
        assert!(t.is_whole() && t.skips_gaps());
        check(&t);
        // All of it is there at once, and there's more to see.
        assert!(
            t.placed().len() * 2 > 3 * with,
            "{} {with}",
            t.placed().len()
        );
        assert_eq!(t.piles().iter().map(|p| p.photos).sum::<u32>(), 6_000);
        let apart = |t: &Timeline| {
            let piles: Vec<f64> = t.piles().iter().map(|pile| pile.x).collect();
            let pitch = t.pitch(t.zoom());
            let far = piles.windows(2).map(|two| (two[1] - two[0]).abs() / pitch);
            far.collect::<Vec<f64>>()
        };
        for far in apart(&t) {
            assert!((0.999..2.001).contains(&far), "{far}");
        }
        assert!((t.piles()[0].x - 128.0).abs() > 0.5 * t.cell() - 1.0);

        // Going closer splits piles, until every photo is there.
        let held = t.times.taken[3_000] as f64;
        let (mut steps, mut most) = (HashSet::new(), 0.0f64);
        let x = 1100.0;
        while t.zoom() < t.zooms().1 * 0.999 {
            let here = t.x_of(held);
            t.zoom_by(1.07, here);
            t.pan(x - t.x_of(held));
            settle(&mut t);
            check(&t);
            steps.insert(t.fitting());
            for far in apart(&t) {
                most = most.max(far);
                assert!((0.999..2.001).contains(&far), "{far}");
            }
            // There's never an empty screen.
            let in_view = t.piles().iter().filter(|p| (0.0..WIDTH).contains(&p.x));
            assert!(in_view.count() as f64 > WIDTH / t.pitch(t.zoom()) / 2.0 - 2.0);
            assert_eq!(t.nearest_outside(), None);
        }
        assert!(steps.len() > 12 && most > 1.9, "{} {most}", steps.len());
        let all = t.piles().iter().all(|pile| pile.photos == pile.shown);
        assert!(all && (t.x_of(held) - x).abs() < 1.0);

        // Time and place agree everywhere, also between piles.
        for x in [0.0, 333.0, 1400.0, 2100.0, WIDTH] {
            assert!((t.x_of(t.time_at(x)) - x).abs() < 0.5, "{x}");
        }

        // Without the gaps, a photo from long before takes no more room.
        let middle = t.middle;
        t.skip_gaps(false);
        settle(&mut t);
        check(&t);
        assert_eq!(t.middle, middle);
    }

    #[test]
    fn nothing_jumps_when_gaps_go() {
        let mut t = timeline(life(60_000));
        t.jump_to(20_000);
        t.zoom_by(40.0, 1400.0);
        settle(&mut t);
        let steps = |frame: usize| match frame {
            0..60 => 1.0,
            60..200 => 1.02,
            _ => 1.0 / 1.02,
        };
        for frame in 0..400 {
            if frame % 100 == 5 {
                t.skip_gaps(!t.skips_gaps());
            }
            let before: HashMap<u32, Placed> = t.placed().iter().map(|p| (p.photo, *p)).collect();
            t.zoom_by(steps(frame), 1400.0);
            t.tick(1.0 / 120.0);
            for placed in t.placed() {
                let Some(before) = before.get(&placed.photo) else {
                    continue;
                };
                let middle = |p: &Placed| p.area.middle();
                if !(0.0..WIDTH).contains(&middle(before).0) {
                    continue;
                }
                // They get there quickly, but not at once.
                let dx = middle(placed).0 - middle(before).0;
                assert!(dx.abs() < 420.0, "{frame}: {dx}");
            }
        }
        settle(&mut t);
        check(&t);
    }

    #[test]
    fn it_gets_everywhere_without_gaps() {
        let times = life(60_000);
        let (first, last) = (times.taken[0], times.taken[59_999]);
        let mut t = timeline(times);
        t.skip_gaps(true);
        settle(&mut t);
        let taken = t.times.taken.clone();
        // An event fills the screen.
        let (from, to) = (taken[30_400], taken[30_000]);
        t.show(from, to);
        assert!(settle(&mut t) < 110);
        check(&t);
        assert!(t.x_of(to as f64) > 0.0 && t.x_of(from as f64) < WIDTH);
        assert!(t.x_of(from as f64) - t.x_of(to as f64) > WIDTH * 0.4);
        // All of it, and back.
        let before = (t.middle, t.zoom);
        t.show_whole();
        settle(&mut t);
        assert!(t.is_whole());
        t.show_whole();
        settle(&mut t);
        assert!((t.x_of(before.0) - WIDTH / 2.0).abs() < 1.0 && t.zoom == before.1);
        // To both ends, and never beyond.
        for (to, end, side) in [(1e6, last, WIDTH - 128.0), (-1e6, first, 128.0)] {
            t.turn(to);
            settle(&mut t);
            let far = (t.x_of(end as f64) - side).abs();
            assert!(far <= t.pitch(t.zoom()) + 1.0, "{far}");
            let there = t.piles().iter().find(|p| (p.from..p.to).contains(&end));
            let x = there.unwrap().x;
            assert!((x - side).abs() < 0.5 * t.pitch(t.zoom()) + 1.0);
        }
        // A screen on, and back.
        t.jump_to(20_000);
        settle(&mut t);
        let before = t.middle;
        t.turn(0.8);
        settle(&mut t);
        assert!((t.x_of(before) - WIDTH * -0.3).abs() < 1.0);
        t.turn(-0.8);
        settle(&mut t);
        assert!((t.x_of(before) - WIDTH / 2.0).abs() < 1.0);
        // Any photo comes into view.
        for position in [59_999, 0, 31_234, 20_010] {
            t.reveal(position);
            settle(&mut t);
            let placed = t.placed().iter().find(|p| p.position == position);
            let area = placed.unwrap().area;
            assert!(area.x >= 0.0 && area.x + area.width <= WIDTH);
            assert!((area.x - t.place_of(position).x).abs() < 0.01);
        }
        t.go_to(taken[45_000] as f64);
        settle(&mut t);
        assert!((t.x_of(taken[45_000] as f64) - WIDTH / 2.0).abs() < 1.0);
        // The strip below shows the same as before.
        t.scrub(700.0);
        settle(&mut t);
        assert!((t.overview_x(t.middle) - 700.0).abs() < 40.0);
        // Letting go, it comes to rest further on.
        t.jump_to(20_000);
        let before = t.middle;
        t.glide(-4000.0);
        assert!(settle(&mut t) > 40 && t.middle < before);
        // Going closer to a photo ends at that photo.
        t.zoom_by(1e-9, 1400.0);
        settle(&mut t);
        let one = t.placed()[t.placed().len() / 3];
        t.point(Some(one.area.middle()));
        settle(&mut t);
        for _ in 0..240 {
            t.zoom_by(1.06, one.area.middle().0);
            t.tick(1.0 / 120.0);
        }
        settle(&mut t);
        let there = t.placed().iter().find(|p| p.position == one.position);
        let far = there.unwrap().area.middle().0 - one.area.middle().0;
        assert!(far.abs() < 1.2 * t.pitch(t.zoom()), "{far}");
    }

    #[test]
    fn photos_get_larger_when_going_closer() {
        // An hour's walk, with a photo now and then, in a life of many years.
        let mut times = life(60_000);
        let start = times.taken[59_999] - 400 * DAY;
        let walk = (0..40).map(|i| start - i * 90_000);
        times.taken = times.taken.iter().copied().chain(walk).collect();
        times.photos = (0..60_040).collect();
        (times.worth, times.shapes) = Default::default();
        let mut t = timeline(times);
        let far = t.cell();
        t.show(start - 40 * 90_000, start);
        settle(&mut t);
        assert!(t.cell() > far * 1.3, "{} {far}", t.cell());
        let hour = t.cell();
        t.zoom_by(20.0, WIDTH / 2.0);
        settle(&mut t);
        assert!(t.cell() > hour * 1.1, "{} {hour}", t.cell());
        assert!(t.cell() >= 2.0 * WIDE);
    }
}
