//! Photos of everything around the camera, and looking around in them.
//!
//! Directions are right, up and ahead. Those in a photo are as the camera was held, and
//! [`Globe::level`] takes the ones of the world there.

use crate::Pixels;

pub type Vector = [f32; 3];

/// Seconds for a movement by itself to get most of the way.
const PACE: f64 = 0.09;
/// How far up and down the eye can look.
const STEEPEST: f32 = std::f32::consts::FRAC_PI_2;
/// What's in view from the middle to the nearest edge. See [`Gaze::reach`].
const USUAL: f32 = 0.7;
const NEARER: f32 = 0.25;
const PLANET: f32 = 4.2;
const CLOSEST: f32 = 0.06;
const FURTHEST: f32 = 12.0;
/// Between these, straight lines give way to true shapes.
const STRAIGHT: (f32, f32) = (0.6, 2.2);
/// Dragging doesn't turn faster than this from the middle to the nearest edge.
const FASTEST: f32 = 1.4;

/// How everything around the camera got onto a flat picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Like a map of the world: as wide as all directions, and as high as from straight
    /// down to straight up.
    Map,
    /// As two lenses saw it, back to back: two circles, both on their side.
    Lenses,
}

/// A photo of everything around the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Globe {
    pub kind: Kind,
    /// What's right, up and ahead in the world, as directions in the photo.
    pub level: [Vector; 3],
}

/// One of two lenses: its middle as parts of the picture's width and height. An angle `a`
/// from straight ahead is `scale * (a + bend * a³)` of the picture's height away from it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glass {
    pub middle: [f32; 2],
    pub scale: f32,
    pub bend: f32,
}

/// The lenses of an Insta360. Measured on photos of distant things that both of them saw.
pub(crate) const GLASSES: [Glass; 2] = [
    Glass {
        middle: [0.2518, 0.4978],
        scale: 0.3434,
        bend: -0.0643,
    },
    Glass {
        middle: [0.7479, 0.502],
        scale: 0.3434,
        bend: -0.0643,
    },
];

fn dot(a: Vector, b: Vector) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `a` and that much of `b`.
fn add(a: Vector, b: Vector, much: f32) -> Vector {
    [0, 1, 2].map(|i| a[i] + b[i] * much)
}

fn unit(a: Vector) -> Vector {
    let length = dot(a, a).sqrt().max(1e-12);
    a.map(|v| v / length)
}

/// Turns a direction around another one.
fn turned(a: Vector, around: Vector, angle: f32) -> Vector {
    let (sin, cos) = angle.sin_cos();
    let straight = a.map(|v| v * cos);
    let along = add(straight, around, dot(a, around) * (1.0 - cos));
    add(along, cross(around, a), sin)
}

fn smooth(from: f32, to: f32, at: f32) -> f32 {
    let part = ((at - from) / (to - from)).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.3 * r + 0.6 * g + 0.1 * b
}

impl Globe {
    /// Recognizes one by what it looks like. Pictures from a cloud library say nothing
    /// else about themselves.
    pub fn of(pixels: &Pixels) -> Option<Self> {
        let (width, height) = (pixels.width, pixels.height);
        if width.abs_diff(2 * height) > 2 || width < 256 {
            return None;
        }
        if has_circles(pixels) {
            let level = upright(find_up(pixels));
            return Some(Self {
                kind: Kind::Lenses,
                level,
            });
        }
        closes(pixels).then_some(Self {
            kind: Kind::Map,
            level: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        })
    }

    /// Turns what's in view around its middle, clockwise, for photos that aren't level.
    pub fn roll(&mut self, gaze: &Gaze, angle: f32) {
        let ahead = gaze.axes()[2];
        let axis = |i: usize| {
            let mut axis = [0.0; 3];
            axis[i] = 1.0;
            self.in_photo(turned(axis, ahead, angle))
        };
        let level = [axis(0), axis(1), axis(2)];
        // Small errors would add up.
        let up = unit(level[1]);
        let ahead = unit(add(level[2], up, -dot(level[2], up)));
        self.level = [cross(up, ahead), up, ahead];
    }

    /// A direction in the world as one in the photo.
    fn in_photo(&self, [right, up, ahead]: Vector) -> Vector {
        let [x, y, z] = self.level;
        add(add(x.map(|v| v * right), y, up), z, ahead)
    }

    /// What's right, down and ahead for somebody who looks there, in the photo.
    pub(crate) fn axes(&self, gaze: &Gaze) -> [Vector; 3] {
        gaze.axes().map(|axis| self.in_photo(axis))
    }
}

/// What's right, up and ahead, given what's up. Ahead is what the first lens saw, or what
/// was above the camera if that looked up or down.
fn upright(up: Vector) -> [Vector; 3] {
    let level = |axis: Vector| add(axis, up, -dot(axis, up));
    let mut ahead = level([0.0, 0.0, 1.0]);
    if dot(ahead, ahead) < 0.1 {
        ahead = level([0.0, 1.0, 0.0]);
    }
    let ahead = unit(ahead);
    [cross(up, ahead), up, ahead]
}

/// Where a direction is in a photo of two lenses, and how much of it is from the first.
fn in_lenses(direction: Vector) -> ([f32; 2], [f32; 2]) {
    let [x, y, z] = direction;
    let aside = x.hypot(y).max(1e-9);
    let place = |glass: &Glass, side: f32| {
        let angle = aside.atan2(z * side);
        let away = glass.scale * (angle + glass.bend * angle.powi(3)) / aside;
        // The picture is twice as wide as high.
        [
            glass.middle[0] + side * away * y / 2.0,
            glass.middle[1] + away * x,
        ]
    };
    (place(&GLASSES[0], 1.0), place(&GLASSES[1], -1.0))
}

fn color(pixels: &Pixels, x: f32, y: f32) -> [f32; 3] {
    let at = |part: f32, all: u32| ((part * all as f32) as u32).min(all - 1);
    let [r, g, b] = pixels.at(at(x, pixels.width), at(y, pixels.height));
    [r, g, b].map(|v| v as f32 / 255.0)
}

/// Whether there are two circles with nothing around them.
fn has_circles(pixels: &Pixels) -> bool {
    const AROUND: usize = 48;
    // From the middle of one of them, where 1 is half of the height.
    let bright = |circle: f32, away: f32, angle: f32| {
        let (sin, cos) = angle.sin_cos();
        let (x, y) = (
            (circle + 0.5 + cos * away / 2.0) / 2.0,
            0.5 + sin * away / 2.0,
        );
        let inside = (circle / 2.0..circle / 2.0 + 0.5).contains(&x) && (0.0..1.0).contains(&y);
        inside.then(|| luma(color(pixels, x, y)))
    };
    let (mut lit, mut dark, mut corners) = (0, 0, 0);
    for circle in [0.0, 1.0] {
        for i in 0..AROUND {
            let angle = (i as f32 + 0.5) / AROUND as f32 * std::f32::consts::TAU;
            let inside = [0.7, 0.75, 0.8, 0.85].map(|away| bright(circle, away, angle));
            lit += (inside.into_iter().flatten().sum::<f32>() / 4.0 > 0.1) as usize;
            for outside in [1.12, 1.2, 1.3].map(|away| bright(circle, away, angle)) {
                corners += outside.is_some() as usize;
                dark += outside.is_some_and(|bright| bright < 0.07) as usize;
            }
        }
    }
    dark as f32 > 0.93 * corners as f32 && lit > AROUND
}

/// Whether the left edge goes on at the right one, and both others are a single place.
fn closes(pixels: &Pixels) -> bool {
    const PARTS: usize = 32;
    let (width, height) = (pixels.width, pixels.height);
    let deep = (width / 512).max(1);
    let average = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| {
        let step = |range: &std::ops::Range<u32>| (range.len() as u32 / 16).max(1) as usize;
        let (mut sum, mut count) = ([0.0; 3], 0.0);
        for y in ys.clone().step_by(step(&ys)) {
            for x in xs.clone().step_by(step(&xs)) {
                let color = pixels.at(x, y);
                sum = [0, 1, 2].map(|c| sum[c] + color[c] as f32 / 255.0);
                count += 1.0;
            }
        }
        sum.map(|v| v / count)
    };
    let part =
        |i: usize, all: u32| (i as u32 * all / PARTS as u32)..((i as u32 + 1) * all / PARTS as u32);
    let down = |from: u32| -> Vec<[f32; 3]> {
        let parts = (0..PARTS).map(|i| average(from..from + deep, part(i, height)));
        parts.collect()
    };
    let across = |from: u32| -> Vec<[f32; 3]> {
        let parts = (0..PARTS).map(|i| average(part(i, width), from..from + deep));
        parts.collect()
    };
    let apart = |a: &[[f32; 3]], b: &[[f32; 3]]| {
        let pairs = a.iter().flatten().zip(b.iter().flatten());
        pairs.map(|(a, b)| (a - b).abs()).sum::<f32>() / (3 * PARTS) as f32
    };
    let (left, right) = (down(0), down(width - deep));
    let middle = down(width / 2);
    // Plain edges say nothing, and many screenshots have those.
    spread(&left) > 0.05
        && apart(&left, &right) < 0.65 * spread(&left)
        && apart(&left, &middle) > 0.05
        && spread(&across(0)) < 0.2
        && spread(&across(height - deep)) < 0.2
}

/// How different colors are from each other.
fn spread(colors: &[[f32; 3]]) -> f32 {
    let count = colors.len() as f32;
    let each = [0, 1, 2].map(|c| {
        let mean = colors.iter().map(|color| color[c]).sum::<f32>() / count;
        let squares = colors.iter().map(|color| (color[c] - mean).powi(2));
        (squares.sum::<f32>() / count).sqrt()
    });
    each.iter().sum::<f32>() / 3.0
}

/// Something in a photo with an edge.
struct Edge {
    /// Where it is, and the direction across it.
    at: Vector,
    across: Vector,
    strong: f32,
}

/// Finds out what was up when two lenses took a photo.
///
/// What's upright in the world, such as trees and houses, would meet straight above if it
/// went on. The horizon and roofs lie across that. Neither says which end is up, but the
/// sky is brighter, bluer and plainer than the ground.
fn find_up(pixels: &Pixels) -> Vector {
    const WIDTH: usize = 256;
    const HEIGHT: usize = 128;
    const MOST: usize = 4000;
    let angles = |x: f32, y: f32| {
        let around = (x / WIDTH as f32 - 0.5) * std::f32::consts::TAU;
        let high = (0.5 - y / HEIGHT as f32) * std::f32::consts::PI;
        (around.sin_cos(), high.sin_cos())
    };
    // As a map of the world. It's small, so each place is the average of a few.
    let mut map = vec![[0.0f32; 3]; WIDTH * HEIGHT];
    for (i, place) in map.iter_mut().enumerate() {
        const FINE: usize = 4;
        for fine in 0..FINE * FINE {
            let part = |n: usize| (n as f32 + 0.5) / FINE as f32;
            let x = (i % WIDTH) as f32 + part(fine % FINE);
            let y = (i / WIDTH) as f32 + part(fine / FINE);
            let ((sin, cos), (up, level)) = angles(x, y);
            let (first, second) = in_lenses([sin * level, up, cos * level]);
            let [x, y] = if cos > 0.0 { first } else { second };
            let color = color(pixels, x, y);
            *place = [0, 1, 2].map(|c| place[c] + color[c] / (FINE * FINE) as f32);
        }
    }
    let gray: Vec<f32> = map.iter().map(|&color| luma(color)).collect();
    let at = |x: usize, y: usize| gray[y.min(HEIGHT - 1) * WIDTH + x % WIDTH];
    let blurred: Vec<f32> = (0..WIDTH * HEIGHT)
        .map(|i| {
            let (x, y) = (i % WIDTH + WIDTH, i / WIDTH);
            let row = |y: usize| (at(x - 1, y) + 2.0 * at(x, y) + at(x + 1, y)) / 4.0;
            (row(y.saturating_sub(1)) + 2.0 * row(y) + row(y + 1)) / 4.0
        })
        .collect();

    // Which way it gets brighter, bluer and plainer, and what has an edge.
    let mut edges = Vec::new();
    let (mut sky, mut total) = ([[0.0; 3]; 3], [0.0; 3]);
    let (mut middle, mut area) = ([0.0; 3], 0.0);
    for (i, [red, _, blue]) in map.iter().enumerate() {
        let (x, y) = (i % WIDTH, i / WIDTH);
        let ((sin, cos), (up, level)) = angles(x as f32 + 0.5, y as f32 + 0.5);
        let place = [sin * level, up, cos * level];
        let value = |x: usize, y: usize| blurred[y.min(HEIGHT - 1) * WIDTH + x % WIDTH];
        let right = (value(x + 1, y) - value(x + WIDTH - 1, y)) / 2.0 / level.max(0.1);
        let down = (value(x, y + 1) - value(x, y.saturating_sub(1))) / 2.0;
        let steep = right.hypot(down);
        if steep > 0.015 {
            let east = [cos, 0.0, -sin];
            let north = [-sin * up, level, -cos * up];
            edges.push(Edge {
                at: place,
                across: unit(add(east.map(|v| v * right), north, -down)),
                strong: steep.min(0.1) * level,
            });
        }
        let values = [gray[i], blue - red, -steep.min(0.1)];
        for (value, (sky, total)) in values.into_iter().zip(sky.iter_mut().zip(&mut total)) {
            *sky = add(*sky, place, value * level);
            *total += value * level;
        }
        middle = add(middle, place, level);
        area += level;
    }
    let sky: Vec<Vector> = (sky.iter().zip(total))
        .map(|(sky, total)| add(*sky, middle, -total / area).map(|v| v / area))
        .collect();
    edges.sort_unstable_by(|a, b| b.strong.total_cmp(&a.strong));
    let edges: Vec<Edge> = edges.into_iter().take(2 * MOST).step_by(2).collect();
    let strength = edges.iter().map(|edge| edge.strong).sum::<f32>().max(1e-6);

    let score = |up: Vector| {
        let votes = edges.iter().map(|edge| {
            let (slant, high) = (dot(up, edge.across), dot(up, edge.at));
            let upright = (-(slant / 0.05).powi(2) / 2.0).exp() * (1.0 - high * high);
            let level = ((1.0 - slant.abs()) / 0.02).powi(2) + (high / 0.35).powi(2);
            edge.strong * (upright + (-level / 2.0).exp())
        });
        let [bright, blue, plain] = [0, 1, 2].map(|i| dot(up, sky[i]));
        let sky = 0.3 * bright + 0.5 * blue + plain;
        // Cameras on a stick are tipped forward or back, but hardly ever to the side.
        let aside = 0.2 * up[0] * up[0];
        (votes.sum::<f32>() / strength - aside, sky)
    };
    // Edges say the same about both ends, so one half of all directions will do.
    const DIRECTIONS: usize = 900;
    let mut best = ([0.0, 1.0, 0.0], f32::MIN);
    for i in 0..DIRECTIONS {
        let high = (i as f32 + 0.5) / DIRECTIONS as f32;
        let around = i as f32 * 2.399_963_2;
        let level = (1.0 - high * high).sqrt();
        let up = [level * around.cos(), high, level * around.sin()];
        let (votes, sky) = score(up);
        if votes + sky.abs() > best.1 {
            best = (up.map(|v| v * sky.signum()), votes + sky.abs());
        }
    }
    // Then closer and closer.
    for step in [0.04, 0.02, 0.01, 0.005] {
        let [right, _, ahead] = upright(best.0);
        for (x, y) in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (x as f32, y as f32))) {
            let up = unit(add(add(best.0, right, x * step), ahead, y * step));
            let (votes, sky) = score(up);
            if votes + sky > best.1 {
                best = (up, votes + sky);
            }
        }
    }
    best.0
}

/// Where somebody looks who stands in the middle of a globe, and how much they see.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gaze {
    now: Look,
    going_to: Option<Look>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    /// To the right, and up, in radians.
    turn: f32,
    rise: f32,
    /// See [`Gaze::reach`].
    reach: f32,
}

impl Default for Gaze {
    /// Straight ahead.
    fn default() -> Self {
        Self {
            now: Look {
                turn: 0.0,
                rise: 0.0,
                reach: USUAL,
            },
            going_to: None,
        }
    }
}

impl Gaze {
    /// From so far above that the ground is a ball.
    pub fn planet() -> Self {
        let mut gaze = Self::default();
        (gaze.now.rise, gaze.now.reach) = (-STEEPEST, PLANET);
        gaze
    }

    fn goal(&self) -> Look {
        self.going_to.unwrap_or(self.now)
    }

    /// Whether it's a planet, or on the way there.
    pub fn is_planet(&self) -> bool {
        let goal = self.goal();
        goal.rise < -1.2 && goal.reach > 2.0
    }

    /// Goes up until it's a planet.
    pub fn rise(&mut self) {
        let turn = self.now.turn;
        self.going_to = Some(Look {
            turn,
            ..Self::planet().now
        });
    }

    /// Comes back to the ground, and looks at the horizon.
    pub fn land(&mut self) {
        let turn = self.now.turn;
        self.going_to = Some(Look {
            turn,
            ..Self::default().now
        });
    }

    /// How far it is from the middle of the view to its nearest edge, in distances of the
    /// eye: for a small one, the tangent of half the angle that's in view.
    pub fn reach(&self) -> f32 {
        self.now.reach
    }

    /// How far the eye is behind the middle of the globe. There, straight lines stay
    /// straight. All the way back at 1, shapes stay true, and there's room for everything
    /// in all directions.
    pub(crate) fn behind(&self) -> f32 {
        smooth(STRAIGHT.0, STRAIGHT.1, self.now.reach)
    }

    /// The angle that's in view between the nearest edges, in degrees.
    pub fn angle(&self) -> f32 {
        let (reach, behind) = (self.now.reach, self.behind());
        let (x, z) = onto_globe(reach, behind);
        2.0 * x.atan2(z).to_degrees()
    }

    /// Moves what's in view along with the mouse. Lengths are parts of the way from the
    /// middle to the nearest edge.
    pub fn move_by(&mut self, x: f32, y: f32) {
        self.going_to = None;
        let pace = self.now.reach.min(FASTEST);
        // Further up or down, it's less far around.
        let around = self.now.rise.cos().max(0.35);
        self.now.turn = (self.now.turn - x * pace / around) % std::f32::consts::TAU;
        self.now.rise = (self.now.rise + y * pace).clamp(-STEEPEST, STEEPEST);
    }

    /// Turns what's in view around its middle, clockwise, for somebody who looks straight
    /// down or up.
    pub fn spin(&mut self, angle: f32) {
        self.going_to = None;
        self.now.turn = (self.now.turn + angle * self.now.rise.signum()) % std::f32::consts::TAU;
    }

    /// A closer look, or back to the usual one.
    pub fn toggle(&mut self) {
        let goal = self.goal();
        if self.is_planet() {
            return self.land();
        }
        let reach = match goal.reach / USUAL {
            0.9..1.1 => NEARER,
            _ => USUAL,
        };
        self.going_to = Some(Look { reach, ..goal });
    }

    pub fn zoom_by(&mut self, factor: f64) {
        self.going_to = None;
        self.now.reach = closer(self.now.reach, factor);
    }

    /// Goes there by itself.
    pub fn zoom_to(&mut self, factor: f64) {
        let goal = self.goal();
        self.going_to = Some(Look {
            reach: closer(goal.reach, factor),
            ..goal
        });
    }

    /// Moves on. Returns whether there's more to come.
    pub fn tick(&mut self, seconds: f64) -> bool {
        let Some(to) = self.going_to else {
            return false;
        };
        let part = (1.0 - (-seconds / PACE).exp()) as f32;
        let now = &mut self.now;
        now.turn += (to.turn - now.turn) * part;
        now.rise += (to.rise - now.rise) * part;
        now.reach *= (to.reach / now.reach).powf(part);
        let near = (to.turn - now.turn).abs().max((to.rise - now.rise).abs()) < 1e-3;
        if near && (to.reach / now.reach - 1.0).abs() < 2e-3 {
            self.now = to;
            self.going_to = None;
        }
        self.going_to.is_some()
    }

    /// What's right, down and ahead, in the world.
    fn axes(&self) -> [Vector; 3] {
        let (sin, cos) = self.now.turn.sin_cos();
        let (up, level) = self.now.rise.sin_cos();
        [
            [cos, 0.0, -sin],
            [sin * up, -level, cos * up],
            [sin * level, up, cos * level],
        ]
    }
}

fn closer(reach: f32, factor: f64) -> f32 {
    (reach / factor as f32).clamp(CLOSEST, FURTHEST)
}

/// How far aside and ahead something is on a globe that's seen away from the middle of
/// the view. The shader does the same.
fn onto_globe(away: f32, behind: f32) -> (f32, f32) {
    let (square, back) = (
        away * away + (1.0 + behind).powi(2),
        behind * (1.0 + behind),
    );
    let far = (back + (back * back - square * (behind * behind - 1.0)).sqrt()) / square;
    (far * away, far * (1.0 + behind) - behind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Developer, Edit, Gpu, Place};

    fn near(a: Vector, b: Vector) -> bool {
        dot(add(a, b, -1.0), add(a, b, -1.0)).sqrt() < 1e-3
    }

    /// What a camera with two lenses makes of a world, given what's up for it.
    fn taken(up: Vector, world: impl Fn(Vector) -> [u8; 3]) -> Pixels {
        let level = upright(unit(up));
        Pixels::from_fn(1024, 512, |x, y| {
            let (x, y) = ((x as f32 + 0.5) / 1024.0, (y as f32 + 0.5) / 512.0);
            let second = x > 0.5;
            let (glass, side) = (&GLASSES[second as usize], if second { -1.0 } else { 1.0 });
            let (high, right) = ((x - glass.middle[0]) * 2.0 * side, y - glass.middle[1]);
            let away = high.hypot(right);
            // The other way around, step by step.
            let mut angle = away / glass.scale;
            for _ in 0..20 {
                angle = away / glass.scale / (1.0 + glass.bend * angle * angle);
            }
            if away > 0.49 || angle > 1.9 {
                return [0; 3];
            }
            let (aside, ahead) = (angle.sin() / away.max(1e-6), angle.cos() * side);
            let seen = [right * aside, high * aside, ahead];
            world([0, 1, 2].map(|i| dot(seen, level[i])))
        })
    }

    /// Snow with posts on it below a blue sky.
    fn posts([x, y, z]: Vector) -> [u8; 3] {
        let around = x.atan2(z).to_degrees().rem_euclid(30.0);
        match y {
            _ if y.abs() < 0.5 && around < 4.0 => [40, 30, 20],
            _ if y > 0.0 => [120, 160, 220],
            _ => [200, 200, 200],
        }
    }

    #[test]
    fn two_lenses_are_recognized_however_they_were_held() {
        for up in [
            [0.0, 1.0, 0.0],
            [0.1, -1.0, 0.3],
            [0.0, 0.2, -1.0],
            [0.7, 0.7, 0.1],
        ] {
            let globe = Globe::of(&taken(up, posts)).expect("two circles");
            assert_eq!(globe.kind, Kind::Lenses);
            let off = dot(globe.level[1], unit(up)).acos().to_degrees();
            assert!(
                off < 3.0,
                "{up:?} is {:?}, {off} degrees off",
                globe.level[1]
            );
        }
    }

    #[test]
    fn maps_are_recognized_by_their_edges() {
        let map = |from: f32| {
            Pixels::from_fn(1024, 512, move |x, y| {
                let around = (x as f32 / 1024.0 * from).cos() * 60.0;
                let high = (y as f32 / 512.0 * 3.1).sin();
                [(90.0 + around * high) as u8, (high * 200.0) as u8, 60]
            })
        };
        let globe = Globe::of(&map(std::f32::consts::TAU)).expect("it closes");
        assert_eq!(globe.kind, Kind::Map);
        // Others have the same shape, but another edge on the right, or plain ones.
        let other = Pixels::from_fn(1024, 512, |x, y| {
            let high = if x < 512 { y } else { 511 - y };
            [(high / 2) as u8, 90, (x / 4) as u8]
        });
        assert_eq!(Globe::of(&other), None);
        let page = Pixels::from_fn(1024, 512, |x, y| {
            let words = (100..900).contains(&x) && y % 20 < 9 && x % 7 < 4;
            [if words { 20 } else { 255 }; 3]
        });
        assert_eq!(Globe::of(&page), None);
        assert_eq!(
            Globe::of(&Pixels::from_fn(900, 600, |x, _| [x as u8; 3])),
            None
        );
    }

    /// Each direction has a color of its own, without any edges.
    fn colors(direction: Vector) -> [u8; 3] {
        direction.map(|v| (128.0 + 100.0 * v) as u8)
    }

    #[test]
    fn the_gpu_shows_what_is_in_each_direction() {
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let developer = Developer::new(&Gpu::new().unwrap(), format);
        let map = Pixels::from_fn(1024, 512, |x, y| {
            let around = ((x as f32 + 0.5) / 1024.0 - 0.5) * std::f32::consts::TAU;
            let high = (0.5 - (y as f32 + 0.5) / 512.0) * std::f32::consts::PI;
            let level = high.cos();
            colors([around.sin() * level, high.sin(), around.cos() * level])
        });
        let straight = Globe {
            kind: Kind::Map,
            level: upright([0.0, 1.0, 0.0]),
        };
        let tipped = unit([0.1, -0.8, 0.5]);
        let lenses = Globe {
            kind: Kind::Lenses,
            level: upright(tipped),
        };
        let (width, height) = (300, 200);
        for (picture, globe) in [(map, straight), (taken(tipped, colors), lenses)] {
            let original = developer.load(&picture).unwrap();
            // To all sides, so that every seam is in view once, then a planet and the sky.
            let mut gazes = vec![Gaze::planet(), Gaze::planet()];
            gazes[1].move_by(0.0, 100.0);
            for i in 0..8 {
                let mut gaze = Gaze::default();
                gaze.move_by(i as f32, 0.3);
                gazes.push(gaze);
            }
            for gaze in gazes {
                let mut print = developer.print(&original);
                let place = Place::all(width, height);
                let seen = developer.picture((width, height), |pass| {
                    let edit = Edit::default();
                    developer.draw_around(pass, &mut print, &edit, (&globe, &gaze), place);
                });
                let seen = seen.unwrap();
                let [right, down, ahead] = gaze.axes();
                for (x, y) in (0..height)
                    .step_by(5)
                    .flat_map(|y| (0..width).map(move |x| (x, y)))
                {
                    let across = (x as f32 + 0.5 - 150.0) / 100.0 * gaze.reach();
                    let along = (y as f32 + 0.5 - 100.0) / 100.0 * gaze.reach();
                    let away = across.hypot(along);
                    let (aside, far) = onto_globe(away, gaze.behind());
                    let sideways = add(right.map(|v| v * across), down, along);
                    let way = add(ahead.map(|v| v * far), sideways, aside / away);
                    let (found, wanted) = (seen.at(x, y), colors(way));
                    let alike = found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 4);
                    assert!(alike, "{:?} {x}, {y}: {found:?} {wanted:?}", globe.kind);
                }
            }
        }
    }

    #[test]
    fn going_up_makes_a_planet_and_landing_looks_ahead() {
        let mut gaze = Gaze::default();
        assert!(!gaze.is_planet() && (60.0..90.0).contains(&gaze.angle()));
        gaze.move_by(0.5, 0.0);
        let turn = gaze.now.turn;
        gaze.rise();
        assert!(gaze.is_planet());
        let mut frames = 0;
        while gaze.tick(1.0 / 120.0) {
            frames += 1;
        }
        assert!((30..120).contains(&frames), "{frames}");
        assert_eq!((gaze.now.rise, gaze.now.turn), (-STEEPEST, turn));
        assert!(gaze.angle() > 200.0 && gaze.angle() < 330.0);
        gaze.land();
        while gaze.tick(1.0 / 120.0) {}
        assert!(!gaze.is_planet() && gaze.now.rise == 0.0);
        // Not further than straight up, or out of this world.
        gaze.move_by(0.0, 100.0);
        assert_eq!(gaze.now.rise, STEEPEST);
        gaze.zoom_by(1e-9);
        assert_eq!(gaze.reach(), FURTHEST);
        gaze.zoom_by(1e9);
        assert_eq!(gaze.reach(), CLOSEST);
    }

    #[test]
    fn what_is_dragged_stays_below_the_mouse() {
        let mut gaze = Gaze::default();
        gaze.zoom_by(3.0);
        let before = gaze.axes()[2];
        gaze.move_by(0.4, -0.3);
        // Now it's that far from the middle.
        let [right, down, ahead] = gaze.axes();
        let depth = dot(before, ahead) * gaze.reach();
        let place = (dot(before, right) / depth, dot(before, down) / depth);
        assert!(
            (place.0 - 0.4).abs() < 0.02 && (place.1 + 0.3).abs() < 0.02,
            "{place:?}"
        );
    }

    #[test]
    fn a_planet_spins_with_the_mouse() {
        for mut gaze in [Gaze::planet(), {
            let mut up = Gaze::planet();
            up.move_by(0.0, 100.0);
            up
        }] {
            // What was on the right is at the bottom then.
            let right = gaze.axes()[0];
            gaze.spin(std::f32::consts::FRAC_PI_2);
            assert!(near(gaze.axes()[1], right), "{:?} {right:?}", gaze.axes());
        }
    }

    #[test]
    fn rolling_keeps_the_middle_where_it_is() {
        let mut globe = Globe {
            kind: Kind::Lenses,
            level: upright(unit([0.2, 0.9, -0.3])),
        };
        let mut gaze = Gaze::default();
        gaze.move_by(0.8, 0.3);
        let [right, down, ahead] = globe.axes(&gaze);
        globe.roll(&gaze, std::f32::consts::FRAC_PI_2);
        let after = globe.axes(&gaze);
        assert!(near(after[2], ahead));
        // What was on top is on the right now.
        assert!(
            near(after[0], down.map(|v| -v)) && near(after[1], right),
            "{after:?}"
        );
    }
}
