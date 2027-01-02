//! A slideshow: which photo is up and for how long, how it moves, and how it makes
//! way for the next.
//!
//! Every photo has a frame on screen that stays where it is. What moves is the
//! photo inside, slowly and without stopping until the next one has taken over.

use crate::{
    motion::Glide,
    pictures::{Detail, Picture, Pictures, Want},
    relief::{Around, Reliefs, Stand},
    space::{BESIDE, Way, standing},
    viewer::{onto, scissor},
    wall::{Kind, Plan, Wall},
};
use pica_edit::{Backdrop, Depth, Developer, Edit, Mix, Mixed, Place, Plates};
use pica_grid::Area;
use pica_library::{Told, subject::Subject};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

/// How long each photo can stay, in seconds.
pub const SECONDS: [f64; 6] = [2.0, 3.0, 5.0, 8.0, 12.0, 20.0];
/// How much of a photo has to be left for it to fill the screen.
const ENOUGH: f64 = 0.72;
/// The same if every photo is to move.
const ENOUGH_TO_MOVE: f64 = 0.45;
/// How far a panorama goes by in a second, in screens.
const PACE: f64 = 0.1;
/// No change takes longer, in seconds. Photos keep moving until it's over.
const LONGEST: f64 = 1.8;
/// Photos taken this close to each other, in milliseconds, show the same moment.
const MOMENT: i64 = 10_000;
/// And these were taken at the same occasion.
const OCCASION: i64 = 3 * 3_600_000;
/// Many small steps don't add up to exactly what they should.
const WHISKER: f64 = 1e-6;
/// How long the last photo of a video takes to get dark, in seconds.
const FAREWELL: f64 = 0.6;
/// The controls leave after this time without the mouse.
const IDLE: f64 = 2.5;
/// How long to wait for a photo to become sharp, and to find what it's of.
const PATIENCE: f64 = 10.0;
const GLANCE: f64 = 0.4;
/// How long it takes a photo that's there already to get depth, in seconds.
const DEEPENS: f32 = 1.2;
/// A video stays for as long as it is, but no longer than this many photos.
const AT_MOST: f64 = 3.0;

/// How photos move, and what's between them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effect {
    /// What suits each photo, and how it relates to the one before.
    #[default]
    Automatic,
    KenBurns,
    Fade,
    Slide,
    Cut,
    /// Another [`Mix`] each time.
    Surprise,
    /// Somebody goes around what's in a photo. That needs to know how near everything is.
    Perspective,
    /// The next four are in space.
    Swing,
    Cube,
    Flip,
    /// All photos stand in a row, and the one that's up is in front of them.
    CoverFlow,
    /// All photos hang on a wall, and a camera goes from one to the next.
    Wall(Kind),
    /// All of the screen becomes the next one.
    Mix(Mix),
}

impl Effect {
    /// All of them, by what they're like.
    pub const GROUPS: [(&str, &[Self]); 4] = [
        (
            "Simple",
            &[
                Self::Automatic,
                Self::KenBurns,
                Self::Fade,
                Self::Slide,
                Self::Cut,
                Self::Surprise,
            ],
        ),
        (
            "In Space",
            &[
                Self::Perspective,
                Self::Swing,
                Self::Cube,
                Self::Flip,
                Self::CoverFlow,
                Self::Wall(Kind::Long),
                Self::Wall(Kind::High),
                Self::Mix(Mix::BookFlip),
                Self::Mix(Mix::CardSwipe),
                Self::Mix(Mix::GridFlip),
                Self::Mix(Mix::RibbonTwist),
                Self::Mix(Mix::DominoFall),
                Self::Mix(Mix::Clothesline),
            ],
        ),
        (
            "Fluid",
            &[
                Self::Mix(Mix::Liquid),
                Self::Mix(Mix::Melt),
                Self::Mix(Mix::Bloom),
                Self::Mix(Mix::Rise),
                Self::Mix(Mix::Sweep),
                Self::Mix(Mix::Stretch),
                Self::Mix(Mix::FlutedGlass),
            ],
        ),
        (
            "Playful",
            &[
                Self::Mix(Mix::EchoSlide),
                Self::Mix(Mix::SnakeBlocks),
                Self::Mix(Mix::Gliders),
                Self::Mix(Mix::Multitude),
                Self::Mix(Mix::Photocopy),
            ],
        ),
    ];

    pub fn all() -> impl Iterator<Item = Self> {
        let groups = Self::GROUPS.into_iter();
        groups.flat_map(|(_, effects)| effects.iter().copied())
    }

    /// The one so many after it, or before it.
    pub fn beside(self, by: isize) -> Self {
        let all: Vec<_> = Self::all().collect();
        let at = all.iter().position(|effect| *effect == self).unwrap_or(0);
        all[(at as isize + by).rem_euclid(all.len() as isize) as usize]
    }

    /// Which of the groups it's in.
    pub fn group(self) -> usize {
        let has = |(_, effects): &(&str, &[Self])| effects.contains(&self);
        Self::GROUPS.iter().position(has).unwrap_or(0)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Surprise => "Surprise Me",
            Self::KenBurns => "Ken Burns",
            Self::Fade => "Fade",
            Self::Slide => "Slide",
            Self::Cut => "Cut",
            Self::Perspective => "3D Perspective",
            Self::Swing => "3D Slide",
            Self::Cube => "Cube",
            Self::Flip => "Flip",
            Self::CoverFlow => "Cover Flow",
            Self::Wall(Kind::High) => "Photo Wall",
            Self::Wall(Kind::Long) => "3D Wall",
            Self::Mix(mix) => mix.name(),
        }
    }

    fn way(self) -> Option<Way> {
        match self {
            Self::Swing => Some(Way::Swing),
            Self::Cube => Some(Way::Cube),
            Self::Flip => Some(Way::Flip),
            Self::CoverFlow => Some(Way::Row),
            _ => None,
        }
    }

    fn moves(self) -> bool {
        matches!(self, Self::Automatic | Self::KenBurns) || self.is_mix()
    }

    /// Whether its photos can have depth. Those that turn in space are cards.
    pub fn can_be_deep(self) -> bool {
        self.way().is_none() && self.wall().is_none()
    }

    /// The kind of wall that all of its photos hang on.
    pub fn wall(self) -> Option<Kind> {
        match self {
            Self::Wall(kind) => Some(kind),
            _ => None,
        }
    }

    /// Whether it's up to the user if they have.
    pub fn has_choice_of_depth(self) -> bool {
        self.can_be_deep() && self != Self::Perspective
    }

    /// Whether all of the screen becomes the next photo, and not only the photo does.
    fn is_mix(self) -> bool {
        matches!(self, Self::Surprise | Self::Mix(_))
    }

    /// What a [`Developer`] should have ready for it.
    pub fn mixes(self) -> Vec<Mix> {
        let first = [Mix::Plain];
        match self {
            Self::Surprise => first.into_iter().chain(Mix::ALL).collect(),
            Self::Mix(mix) => vec![Mix::Plain, mix],
            // For what's behind photos.
            Self::Perspective => first.to_vec(),
            _ => Vec::new(),
        }
    }
}

/// What the user likes. It's the same for every slideshow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    pub effect: Effect,
    pub seconds: f64,
    pub shuffled: bool,
    /// What's near moves further than what's far away.
    pub deep: bool,
}

impl Choice {
    pub fn is_deep(self) -> bool {
        self.deep && self.effect.can_be_deep()
    }
}

/// From one photo to the next, and how long that takes in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Cut,
    Dissolve(f64),
    /// Through black.
    Black(f64),
    /// The next one takes the place of this one: from the right, or from the left. How
    /// that looks is up to the effect.
    Push(f64, f64),
    /// The camera goes to the next one, along the wall.
    Go(f64),
    /// All of the screen becomes the next one in this way, or the one before if that's true.
    Mix(f64, Mix, bool),
}

impl Change {
    fn seconds(self) -> f64 {
        match self {
            Self::Cut => 0.0,
            Self::Dissolve(seconds)
            | Self::Black(seconds)
            | Self::Go(seconds)
            | Self::Push(seconds, _)
            | Self::Mix(seconds, ..) => seconds,
        }
    }

    /// How much there is of the photos that leave and of the one that comes.
    fn parts(self, at: f64) -> (f64, f64) {
        match self {
            Self::Cut => (0.0, 1.0),
            Self::Push(..) | Self::Mix(..) => (1.0, 1.0),
            // All of the wall has as much light as its photos together.
            Self::Dissolve(_) | Self::Go(_) => (1.0 - ease(at), ease(at)),
            // Light has to go down faster than it seems to.
            Self::Black(_) => (
                ease(1.0 - at / 0.45).powi(2),
                ease((at - 0.45) / 0.55).powi(2),
            ),
        }
    }
}

/// From 0 to 1, starting and stopping gently.
fn ease(at: f64) -> f64 {
    let at = at.clamp(0.0, 1.0);
    at * at * (3.0 - 2.0 * at)
}

/// Where a photo is on screen from beginning to end.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shot {
    /// What it can be seen through.
    frame: Area,
    /// Where all of it is, which may reach outside.
    from: Area,
    to: Area,
}

impl Shot {
    fn still(frame: Area) -> Self {
        Self {
            frame,
            from: frame,
            to: frame,
        }
    }

    /// Works out how to show a photo of this size. `length` is how many seconds
    /// there are, and every other `turn` goes the other way.
    fn new(
        (width, height): (f64, f64),
        screen: (f64, f64),
        effect: Effect,
        subject: Option<Subject>,
        (turn, length): (u32, f64),
    ) -> Self {
        let all = Area {
            x: 0.0,
            y: 0.0,
            width: screen.0,
            height: screen.1,
        };
        let (across, down) = (screen.0 / width, screen.1 / height);
        let (fit, cover) = (across.min(down), across.max(down));
        let whole = Area {
            x: (screen.0 - width * fit) / 2.0,
            y: (screen.1 - height * fit) / 2.0,
            width: width * fit,
            height: height * fit,
        };
        if effect == Effect::CoverFlow {
            return Self::still(standing((width, height), screen));
        }
        if !effect.moves() {
            return Self::still(whole);
        }
        // The photo at a scale, with a point of it in the middle of a frame, or as
        // near to that as it can be without a gap.
        let aim = |frame: Area, scale: f64, (x, y): (f64, f64)| {
            let (width, height) = (width * scale, height * scale);
            let place = |start: f64, room: f64, size: f64, at: f64| {
                let start_of = start + room / 2.0 - at * size;
                start_of.max(start + room - size).min(start)
            };
            Area {
                x: place(frame.x, frame.width, width, x),
                y: place(frame.y, frame.height, height, y),
                width,
                height,
            }
        };
        let there = |from, to| match turn.is_multiple_of(2) {
            true => (from, to),
            false => (to, from),
        };
        let middle = subject.map_or((0.5, 0.5), Subject::middle);
        let (left, burns) = (fit / cover, effect == Effect::KenBurns);
        let enough = match burns {
            true => ENOUGH_TO_MOVE,
            false => ENOUGH,
        };

        // Along a panorama, to where there's something to see.
        if across < down && left < ENOUGH {
            let far = PACE * length * screen.0 / (width * cover);
            // Between these, the middle of the screen can be anywhere.
            let (first, last) = (left / 2.0, 1.0 - left / 2.0);
            let far = far.min(last - first);
            let right = match subject {
                Some(_) if (middle.0 - 0.5).abs() > 0.05 => middle.0 > 0.5,
                _ => turn.is_multiple_of(2),
            };
            let end = match (subject, right) {
                (Some(_), true) => middle.0.clamp(first + far, last),
                (Some(_), false) => middle.0.clamp(first, last - far),
                (None, true) => (0.5 + far / 2.0).min(last),
                (None, false) => (0.5 - far / 2.0).max(first),
            };
            let start = if right { end - far } else { end + far };
            return Self {
                frame: all,
                from: aim(all, cover, (start, 0.5)),
                to: aim(all, cover, (end, 0.5)),
            };
        }
        if left >= enough {
            // A tall photo has more to show than fits: it ends at what it's of.
            let (from, to) = if left < ENOUGH {
                let far = 0.6 * left.min(1.0 - left);
                let start = match middle.1 > 0.5 {
                    true => middle.1 - far,
                    false => middle.1 + far,
                };
                let wide = aim(all, cover, (middle.0, start));
                (wide, aim(all, cover * 1.08, middle))
            } else {
                let closer = if burns { 1.18 } else { 1.1 };
                let wide = aim(all, cover, middle);
                there(wide, aim(all, cover * closer, middle))
            };
            // Nobody should lose their head.
            let safe = |photo: Area| {
                let people = subject.filter(|subject| subject.people && !burns);
                people.is_none_or(|people| {
                    let high = photo.y + people.y * photo.height;
                    let low = high + people.height * photo.height;
                    let left = photo.x + people.x * photo.width;
                    let right = left + people.width * photo.width;
                    let x = left > -1.0 && right < screen.0 + 1.0;
                    // Hair isn't part of a face.
                    let hair = 0.25 * (low - high);
                    x && high - hair > -1.0 && low < screen.1 + 1.0
                })
            };
            if safe(from) && safe(to) {
                return Self {
                    frame: all,
                    from,
                    to,
                };
            }
        }
        let (from, to) = there(aim(whole, fit, middle), aim(whole, fit * 1.06, middle));
        Self {
            frame: whole,
            from,
            to,
        }
    }

    /// Where the photo is at a part of its time.
    fn at(&self, part: f64) -> Area {
        let part = part.clamp(0.0, 1.0);
        let (from, to) = (self.from.width, self.to.width);
        // It seems to grow evenly if it grows by the same factor all the time.
        let grown = from * (to / from).powf(part);
        let way = match (to - from).abs() < 1e-6 {
            true => part,
            false => (grown - from) / (to - from),
        };
        self.from.towards(self.to, way)
    }
}

/// One photo on screen.
struct Slide {
    photo: u32,
    edit: Edit,
    /// As it looks with its edit, in pixels.
    size: (f64, f64),
    effect: Effect,
    subject: Option<Subject>,
    turn: u32,
    /// How long it has been moving, and for how long it can.
    age: f64,
    length: f64,
    /// Faster or slower, since the user changed their mind about that.
    rate: f64,
    /// How much of it there was and how far to the right it was, in screens, when
    /// the change began.
    part: f64,
    offset: f64,
    /// It's a video of so many seconds, and how long it has been waited for.
    film: Option<f64>,
    waited: f64,
    /// Where it doesn't fill the screen, there's itself behind it, and not black.
    backed: bool,
    /// How much depth it has, and how near is what stays in its place then, if that's known.
    deep: Glide,
    pivot: Option<f32>,
    /// Which wall it hangs on.
    wall: Option<u32>,
    /// How far somebody was who goes around it when the change began, see [`Around`].
    swung: f64,
}

impl Slide {
    fn shot(&self, screen: Area) -> Shot {
        let (time, size) = ((self.turn, self.length), (screen.width, screen.height));
        Shot::new(self.size, size, self.effect, self.subject, time)
    }

    /// Where its depth is measured.
    fn middle(&self) -> (f64, f64) {
        self.subject.map_or((0.5, 0.5), Subject::middle)
    }

    /// How many pixels its longer side has on the screen.
    fn longest(&self, screen: Area) -> f64 {
        let shot = self.shot(screen);
        let wide = shot.from.width.max(shot.to.width);
        wide * (self.size.1 / self.size.0).max(1.0)
    }
}

/// One of the photos in a row.
struct Beside {
    /// How many come between it and the one that's up, and on which side.
    place: isize,
    slide: Slide,
    /// It isn't there right away, but comes out of the dark.
    there: f64,
    /// How much it stands out from a wall, because the mouse is on it.
    raised: f64,
}

/// A wall with photos on it.
struct Hung {
    number: u32,
    wall: Wall,
    /// Those that are in view or will be soon.
    photos: Vec<Beside>,
}

/// A photo that's to come as soon as it's ready.
#[derive(Clone, Copy, Debug)]
struct Asked {
    at: usize,
    /// The way to go if it can't be opened.
    by: isize,
    /// Somebody is waiting for it.
    now: bool,
    waited: f64,
}

/// The app makes way for the slideshow, and comes back after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// The app goes dark.
    Opening,
    Playing,
    /// The last photo goes dark.
    Closing,
    /// The app is there again, below less and less black.
    Leaving,
    Over,
}

/// Where the picture from before a change is, if all of the screen becomes the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Before {
    /// It's drawn again and again, as photos move.
    Drawn,
    /// There was a change already. What's seen of that now is the picture, once it's kept.
    Seen,
    Kept,
}

/// Something to draw on, and where the slideshow is on it, in pixels.
#[derive(Clone, Copy)]
struct Canvas {
    screen: Area,
    target: (u32, u32),
}

impl Canvas {
    /// Where an area of the screen is, and that far to the right.
    fn place(&self, area: Area, by: f64) -> Area {
        Area {
            x: area.x + self.screen.x + by,
            y: area.y + self.screen.y,
            ..area
        }
    }
}

/// An area from its left and top to its right and bottom, in whole pixels.
fn whole(area: Area) -> [f32; 4] {
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let [x, y, right, bottom] = [area.x, area.y, right, bottom].map(|v| v.round() as f32);
    [x, y, right - x, bottom - y]
}

/// How many milliseconds are between two photos.
fn apart(a: Option<i64>, b: Option<i64>) -> i64 {
    a.zip(b).map_or(MOMENT + 1, |(a, b)| (a - b).abs())
}

/// A video that's on screen or about to be, and what it should do now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Film {
    pub photo: u32,
    /// Where it is if nothing held it up, in seconds.
    pub at: f64,
    pub plays: bool,
    /// From 0 to 1.
    pub loud: f64,
}

/// By how much to change sound that's to seem so loud, from 0 to 1. To the ear, half of
/// it is still most of it.
pub fn heard(loud: f64) -> f32 {
    (loud * loud) as f32
}

/// How many seconds a photo is there. It's so many times as wide as what would fill the
/// screen, was taken so long after the one before it, and is a video if it has a length.
fn stay(choice: Choice, screens: f64, apart: Option<i64>, film: Option<f64>) -> f64 {
    let seconds = choice.seconds;
    // Nobody may know how long it is.
    if let Some(film) = film.filter(|film| *film > 0.0) {
        return film.max(SECONDS[0]).min(AT_MOST * seconds);
    }
    if choice.effect != Effect::Automatic {
        return seconds;
    }
    // They're much the same.
    if apart.is_some_and(|apart| apart <= MOMENT) {
        return seconds * 0.6;
    }
    // A panorama takes longer to look at.
    if 1.0 / screens >= ENOUGH {
        return seconds;
    }
    ((screens - 1.0) / PACE - LONGEST).clamp(seconds, 3.0 * seconds)
}

/// How long a slideshow is going to be as a video, in seconds. For each photo, there's how
/// wide it is for its height, if that's known, when it was taken, and how long it is if it's
/// a video itself. `screen` is how wide the whole video is for its height.
pub fn length(
    photos: impl IntoIterator<Item = (Option<f64>, Option<i64>, Option<f64>)>,
    choice: Choice,
    screen: f64,
) -> f64 {
    let mut before = None;
    let mut sum = 0.0;
    for (shape, taken, film) in photos {
        let since = before.replace(taken).map(|before| apart(before, taken));
        sum += stay(choice, shape.unwrap_or(1.0) / screen, since, film);
    }
    sum + FAREWELL
}

type About = Box<dyn Fn(u32) -> Told>;

pub struct Slides {
    /// In the order they were given.
    given: Vec<u32>,
    /// In the order they're shown.
    list: Vec<u32>,
    /// Which of them is up.
    at: usize,
    choice: Choice,
    playing: bool,
    /// From the first photo to the last and no further.
    once: bool,
    about: About,
    pub phase: Phase,
    /// How much of the app is covered by black.
    dark: Glide,
    /// How much light the photos have.
    light: Glide,
    /// Slows down before a pause, and picks up after it.
    pace: Glide,
    pub controls: Glide,
    idle: f64,
    /// All seconds that it was there.
    #[cfg(feature = "shot")]
    pub clock: f64,
    /// The mouse is on them.
    pub held: bool,
    /// What's on screen, the latest last.
    scene: Vec<Slide>,
    /// The row, while photos stand in one. The one that's up is part of it.
    row: Vec<Beside>,
    /// The wall that the photo that's up hangs on, and before that one that it makes way
    /// for. The plan is for the next one.
    walls: Vec<Hung>,
    plan: Option<Arc<Plan>>,
    /// Somebody looks at the wall from afar, and it played before that.
    far: Option<bool>,
    /// It began there, so that's also where somebody goes back to from a photo.
    begins_far: bool,
    /// Somebody has the wall in their hand, and whether they've moved it.
    held_wall: Option<bool>,
    /// The photo on it that's chosen with the mouse or the keys.
    chosen: Option<usize>,
    /// Where the mouse is on the screen, with both parts from 0 to 1.
    mouse: Option<(f64, f64)>,
    /// What's going on between them, since when, and how far that moves them.
    change: Option<(Change, f64, f64)>,
    /// How long this photo has been up, and how long it's going to be.
    stayed: f64,
    stays: f64,
    asked: Option<Asked>,
    turn: u32,
    /// They can't be opened.
    broken: HashSet<u32>,
    /// Videos that can't be played, so that they're shown like photos.
    stills: HashSet<u32>,
    subjects: HashMap<u32, Option<Subject>>,
    screen: Area,
    /// The last frame wasn't the same as the next.
    moving: bool,
    seed: u64,
    /// Which surprise is first.
    lucky: usize,
    /// For changes of the whole screen.
    plates: Option<Plates>,
    before: Before,
    /// What's behind a photo, for each time that it's there.
    backdrops: HashMap<(u32, usize), Backdrop>,
    reliefs: Reliefs,
    /// The shaders for them are there.
    carves: bool,
}

impl Slides {
    /// Starts with the photo at `at`. `seed` is for shuffling.
    pub fn new(
        list: Vec<u32>,
        at: usize,
        choice: Choice,
        seed: u64,
        about: impl Fn(u32) -> Told + 'static,
    ) -> Self {
        let on = |seconds: f32| {
            let mut glide = Glide::new(seconds);
            glide.go(true);
            glide
        };
        let mut light = on(0.2);
        light.tick(1.0);
        let mut slides = Self {
            given: list.clone(),
            list,
            at: 0,
            choice,
            playing: true,
            once: false,
            about: Box::new(about),
            phase: Phase::Opening,
            dark: on(0.25),
            light,
            pace: on(0.4),
            controls: Glide::new(0.2),
            idle: 0.0,
            #[cfg(feature = "shot")]
            clock: 0.0,
            held: false,
            scene: Vec::new(),
            row: Vec::new(),
            walls: Vec::new(),
            plan: None,
            far: None,
            begins_far: false,
            held_wall: None,
            chosen: None,
            mouse: None,
            change: None,
            stayed: 0.0,
            stays: 0.0,
            asked: None,
            turn: 0,
            broken: HashSet::new(),
            stills: HashSet::new(),
            subjects: HashMap::new(),
            screen: Area::default(),
            moving: true,
            seed,
            lucky: (seed % Mix::ALL.len() as u64) as usize,
            plates: None,
            before: Before::Drawn,
            backdrops: HashMap::new(),
            reliefs: Reliefs::default(),
            carves: false,
        };
        slides.order(at);
        slides.ask(slides.at, 1, false);
        slides
    }

    /// The same for who only wants to look around: all photos are seen from afar, and
    /// nothing goes on by itself.
    pub fn looking_around(mut self) -> Self {
        (self.far, self.begins_far, self.playing) = (Some(false), true, false);
        self.chosen = Some(self.at);
        self.pace.jump(false);
        self
    }

    /// One for a video: every photo comes once, and then it's over. It's dark already.
    pub fn once(
        list: Vec<u32>,
        choice: Choice,
        seed: u64,
        about: impl Fn(u32) -> Told + 'static,
    ) -> Self {
        let mut slides = Self::new(list, 0, choice, seed, about);
        slides.once = true;
        slides.phase = Phase::Playing;
        slides.dark.jump(true);
        slides.light = Glide::new(FAREWELL as f32);
        slides.light.jump(true);
        slides
    }

    /// Puts the list in order again, or out of it. The photo at a place in the list
    /// as it was given is the one that's up.
    fn order(&mut self, at: usize) {
        self.plan = None;
        self.list.clone_from(&self.given);
        self.at = at.min(self.list.len().saturating_sub(1));
        if self.choice.shuffled && self.list.len() > 2 {
            // This one first, then the others in any order.
            self.list.swap(0, self.at);
            self.at = 0;
            for last in (2..self.list.len()).rev() {
                let any = 1 + (self.random() % last as u64) as usize;
                self.list.swap(last, any);
            }
        }
    }

    fn random(&mut self) -> u64 {
        self.seed = self.seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut n = self.seed;
        n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        n ^ (n >> 31)
    }

    /// The photo that's up.
    pub fn photo(&self) -> Option<u32> {
        self.scene.last().map(|slide| slide.photo)
    }

    /// The one that somebody means: the one that's up, or that stands out on a wall.
    pub fn meant(&self) -> Option<u32> {
        let chosen = self.chosen.filter(|_| self.far.is_some());
        let chosen = chosen.and_then(|at| self.list.get(at).copied());
        chosen.or_else(|| self.photo())
    }

    /// All photos, in the order they're shown.
    pub fn list(&self) -> &[u32] {
        &self.list
    }

    /// How much of the list has been shown, from 0 to 1.
    pub fn progress(&self) -> f64 {
        let part = (self.stayed / self.stays.max(1e-6)).min(1.0);
        (self.at as f64 + part) / self.list.len().max(1) as f64
    }

    /// Seconds until the last photo is gone, once it's up.
    pub fn left(&self) -> Option<f64> {
        let farewell = self.light.value() as f64 * FAREWELL;
        match self.phase {
            Phase::Closing => Some(farewell),
            _ if !self.once || self.asked.is_some() || self.scene.is_empty() => None,
            _ if self.after(self.at).is_some() => None,
            _ => Some((self.stays - self.stayed).max(0.0) + farewell),
        }
    }

    /// Its number, and how many there are.
    pub fn place(&self) -> (usize, usize) {
        (self.at + 1, self.list.len())
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Whether it waits for the photo that comes next, which has been asked for.
    #[cfg(feature = "shot")]
    pub fn waits(&self) -> bool {
        self.phase == Phase::Playing && self.asked.is_some()
    }

    /// Whether the photos have the screen to themselves.
    pub fn has_screen(&self) -> bool {
        matches!(self.phase, Phase::Playing | Phase::Closing)
    }

    /// How dark it is where the app is.
    pub fn darkness(&self) -> f32 {
        self.dark.value()
    }

    /// Whether none of the photos can be shown.
    pub fn is_hopeless(&self) -> bool {
        self.list.iter().all(|photo| self.broken.contains(photo))
    }

    /// Someone is there, so the controls are, too.
    pub fn wake(&mut self) {
        self.idle = 0.0;
        // From afar, they're only there for a mouse that looks for them.
        let wanted = self.far.is_none() || self.held || self.mouse.is_some_and(|m| m.1 > 0.8);
        self.controls.go(self.phase == Phase::Playing && wanted);
    }

    pub fn play(&mut self, on: bool) {
        if on && self.far.is_some() {
            self.far = Some(true);
            return self.enter();
        }
        self.playing = on;
        self.pace.go(on);
        self.wake();
    }

    /// Fades out. It's over a moment later.
    pub fn stop(&mut self) {
        if matches!(self.phase, Phase::Opening | Phase::Playing) {
            // Nothing was there yet.
            let early = self.phase == Phase::Opening;
            self.phase = if early {
                Phase::Leaving
            } else {
                Phase::Closing
            };
            self.light.go(false);
            self.controls.go(false);
            self.dark.go(!early);
        }
    }

    /// Goes some photos on, or back.
    pub fn go(&mut self, by: isize) {
        if let Some(played) = self.far.take() {
            self.play(played);
        }
        let from = self.asked.filter(|asked| asked.now);
        let from = from.map_or(self.at, |asked| asked.at);
        if let Some(at) = self.beside(from, by) {
            self.ask(at, by, true);
        }
    }

    fn ask(&mut self, at: usize, by: isize, now: bool) {
        self.asked = Some(Asked {
            at,
            by,
            now,
            waited: 0.0,
        });
    }

    /// The next one that can be shown, starting over after the last.
    fn beside(&self, at: usize, by: isize) -> Option<usize> {
        let count = self.list.len();
        let step = by.signum();
        let mut to = at;
        for _ in 1..count {
            to = (to as isize + step).rem_euclid(count as isize) as usize;
            if !self.broken.contains(&self.list[to]) {
                return Some(to);
            }
        }
        None
    }

    /// The one that comes by itself after a place in the list.
    fn after(&self, at: usize) -> Option<usize> {
        self.beside(at, 1).filter(|to| !self.once || *to > at)
    }

    /// The photo that's next, if it comes within this time.
    pub fn due(&self, seconds: f64) -> Option<u32> {
        let due = self.asked.is_some() || self.stayed + seconds >= self.stays - WHISKER;
        self.ahead().next().filter(|_| due)
    }

    /// These aren't there any more, and others may get their numbers.
    pub fn forget(&mut self, photos: &HashSet<u32>) {
        self.broken.extend(photos);
        if self.photo().is_some_and(|photo| photos.contains(&photo)) {
            match self.once {
                true => self.stays = self.stayed,
                false => self.go(1),
            }
        }
    }

    /// How many of the photos can't be shown.
    pub fn missing(&self) -> usize {
        let missing = |photo: &&u32| self.broken.contains(*photo);
        self.list.iter().filter(missing).count()
    }

    /// Shows this photo again, because it would look different now.
    fn again(&mut self) {
        if !self.scene.is_empty() {
            self.ask(self.at, 1, true);
        }
    }

    pub fn choice(&self) -> Choice {
        self.choice
    }

    pub fn choose(&mut self, choice: Choice) {
        let before = std::mem::replace(&mut self.choice, choice);
        if before.shuffled != choice.shuffled {
            let photo = self.list.get(self.at).copied();
            let at = self.given.iter().position(|p| Some(*p) == photo);
            self.order(at.unwrap_or(0));
            self.asked = None;
            self.hang_again();
            if self.scene.is_empty() {
                self.ask(self.at, 1, false);
            }
        }
        if before.effect != choice.effect {
            // From one wall to another, somebody still looks around.
            if choice.effect.wall().is_none()
                && let Some(played) = self.far.take()
            {
                self.play(played);
            }
            // That can only be seen with the next one.
            let next = self.beside(self.at, 1);
            let next = next.filter(|_| choice.effect.is_mix() && self.playing);
            match next.filter(|_| !self.scene.is_empty()) {
                Some(next) => self.ask(next, 1, false),
                None => self.again(),
            }
        } else if self.scene.last().is_some_and(|slide| slide.film.is_some()) {
            // It can't go faster.
            self.stays = self.stay(&self.scene[self.scene.len() - 1], None);
        } else if before.seconds != choice.seconds && self.stays > 0.0 {
            self.stays *= choice.seconds / before.seconds;
            let left = (self.stays - self.stayed).max(0.0) + LONGEST;
            if let Some(slide) = self.scene.last_mut() {
                slide.rate = ((slide.length - slide.age) / left).clamp(0.0, 4.0);
            }
        }
        self.wake();
    }

    /// Plays something else. If the photo that's up is part of it, it stays.
    pub fn set_list(&mut self, list: Vec<u32>, at: usize) {
        let photo = self.photo();
        let same = photo.and_then(|photo| list.iter().position(|p| *p == photo));
        self.given = list;
        self.order(same.unwrap_or(at));
        self.asked = None;
        match same {
            Some(_) => self.hang_again(),
            None => self.ask(self.at, 1, true),
        }
        self.wake();
    }

    /// Takes the photo that's up out of the show, and goes on.
    pub fn drop_photo(&mut self) {
        let Some(photo) = self.photo() else { return };
        self.broken.insert(photo);
        self.go(1);
    }

    /// The photos to come, the next one first.
    fn ahead(&self) -> impl Iterator<Item = u32> {
        let asked = self.asked.map(|asked| asked.at);
        let next = asked.or_else(|| self.after(self.at));
        let after = next.and_then(|next| self.after(next));
        let photo = |at: usize| self.list.get(at).copied();
        next.into_iter().chain(after).filter_map(photo)
    }

    /// Videos that play, and those to have ready because they're next.
    pub fn films(&self) -> Vec<Film> {
        let mut films: Vec<Film> = Vec::new();
        if self.phase >= Phase::Leaving {
            return films;
        }
        let light = (self.light.value() * self.pace.value()) as f64;
        for (i, slide) in self.scene.iter().enumerate().rev() {
            if slide.film.is_none() {
                continue;
            }
            let loud = self.share(i) * light;
            match films.iter_mut().find(|film| film.photo == slide.photo) {
                // It makes way for itself.
                Some(film) => film.loud = (film.loud + loud).min(1.0),
                None => films.push(Film {
                    photo: slide.photo,
                    at: slide.age,
                    plays: self.playing,
                    loud,
                }),
            }
        }
        for photo in self.ahead() {
            let known = films.iter().any(|film| film.photo == photo);
            if !known && self.film(photo).is_some() {
                films.push(Film {
                    photo,
                    at: 0.0,
                    plays: false,
                    loud: 0.0,
                });
            }
        }
        films
    }

    /// How long a video is that can be played.
    fn film(&self, photo: u32) -> Option<f64> {
        let plays = !self.stills.contains(&photo);
        (self.about)(photo).seconds.filter(|_| plays)
    }

    /// This video can't be played, so that the picture that stands for it has to do.
    pub fn stand_still(&mut self, photo: u32) {
        self.stills.insert(photo);
        let seconds = self.choice.seconds;
        for slide in self.scene.iter_mut().filter(|slide| slide.photo == photo) {
            slide.film = None;
        }
        if self.photo() == Some(photo) {
            self.stays = seconds;
        }
    }

    /// Pictures to load, most wanted first.
    pub fn wants(&self, pictures: &mut Pictures) -> Vec<Want> {
        let mut wants = Vec::new();
        for slide in self.scene.iter().rev() {
            wants.push((slide.photo, Detail::Thumb));
        }
        let mut more = |photo: u32, slide: Option<&Slide>| {
            wants.push((photo, Detail::Thumb));
            wants.push((photo, Detail::Screen));
            // A panorama shows less of itself, so that has to be sharper.
            if let Some(picture) = pictures.get(photo)
                && picture.detail >= Detail::Screen
                && self.too_soft(photo, picture, slide)
            {
                wants.push((photo, Detail::Full));
            }
        };
        if let Some(slide) = self.scene.last() {
            more(slide.photo, Some(slide));
        }
        self.ahead().for_each(|photo| more(photo, None));
        let back = self.beside(self.at, -1);
        wants.extend(back.map(|at| (self.list[at], Detail::Thumb)));
        if self.choice.effect == Effect::CoverFlow {
            let mut row = self.in_a_row();
            row.sort_by_key(|(place, _)| place.abs());
            for (place, at) in row {
                wants.push((self.list[at], Detail::Thumb));
                if place.abs() == 1 {
                    wants.push((self.list[at], Detail::Screen));
                }
            }
        }
        let around = self.around().into_iter();
        wants.extend(around.map(|at| (self.list[at], Detail::Thumb)));
        // Somebody may open that.
        let chosen = self.chosen.filter(|_| self.far.is_some());
        wants.extend(chosen.map(|at| (self.list[at], Detail::Screen)));
        wants
    }

    /// What stands in a row with the photo that's up, and where.
    fn in_a_row(&self) -> Vec<(isize, usize)> {
        if self.list.is_empty() {
            return Vec::new();
        }
        // There are three prints of each photo.
        let count = self
            .list
            .iter()
            .filter(|photo| !self.broken.contains(photo));
        let sides = ((3 * count.take(BESIDE).count()).saturating_sub(1) / 2).min(BESIDE);
        let mut row = vec![(0, self.at)];
        for way in [-1, 1] {
            let mut at = self.at;
            for step in 1..=sides as isize {
                let Some(next) = self.beside(at, way) else {
                    break;
                };
                at = next;
                row.push((way * step, at));
            }
        }
        row
    }

    /// Lets photos stand in a row, if they're to do that. Returns whether some are still
    /// coming out of the dark.
    fn line_up(&mut self, seconds: f64, pictures: &mut Pictures) -> bool {
        let is_row = |slide: &Slide| slide.effect == Effect::CoverFlow;
        if !self.scene.last().is_some_and(is_row) {
            // It stays as it was until it's gone.
            if !self.scene.iter().any(is_row) {
                self.row.clear();
            }
            return false;
        }
        let before = std::mem::take(&mut self.row);
        self.row = self.gather(before, self.in_a_row(), 0, seconds, pictures);
        self.row.iter().any(|one| one.there < 1.0)
    }

    /// Photos that are there together, as far as they have been loaded. Each has a place
    /// and where it is in the list. `before` is what was there, and `up` the place of the
    /// one that's up.
    fn gather(
        &self,
        mut before: Vec<Beside>,
        places: Vec<(isize, usize)>,
        up: isize,
        seconds: f64,
        pictures: &mut Pictures,
    ) -> Vec<Beside> {
        let mut all = Vec::with_capacity(places.len());
        for (place, at) in places {
            let photo = self.list[at];
            let known = before.iter().position(|one| one.slide.photo == photo);
            if let Some(known) = known {
                let one = before.swap_remove(known);
                let there = (one.there + seconds / 0.3).min(1.0);
                all.push(Beside {
                    place,
                    there,
                    ..one
                });
            } else if let Some(picture) = pictures.get(photo) {
                let slide = self.slide(photo, picture, self.film(photo));
                // The one that's up comes with the light of the change.
                let there = if place == up { 1.0 } else { 0.0 };
                all.push(Beside {
                    place,
                    slide,
                    there,
                    raised: 0.0,
                });
            }
        }
        all
    }

    /// The wall that the photo that's up hangs on.
    fn hung(&self) -> Option<&Hung> {
        let number = self.scene.last()?.wall?;
        self.walls.last().filter(|hung| hung.number == number)
    }

    fn hung_mut(&mut self) -> Option<&mut Hung> {
        let number = self.scene.last()?.wall?;
        let last = self.walls.last_mut();
        last.filter(|hung| hung.number == number)
    }

    /// What's on the wall near the photo that's up, and on the way to the next.
    fn around(&self) -> Vec<usize> {
        let Some(hung) = self.hung() else {
            return Vec::new();
        };
        let next = self.asked.map(|asked| asked.at);
        let next = next.or_else(|| self.after(self.at));
        let mut near = hung.wall.near(next.filter(|_| self.far.is_none()));
        near.retain(|at| {
            let photo = self.list.get(*at);
            photo.is_some_and(|photo| !self.broken.contains(photo))
        });
        near
    }

    /// Where all photos go that hang on a wall with one of them.
    fn plan(&mut self, kind: Kind, at: usize) -> Arc<Plan> {
        let same = |plan: &&Arc<Plan>| plan.has(at) && plan.kind() == kind;
        if let Some(plan) = self.plan.as_ref().filter(same) {
            return plan.clone();
        }
        let most = kind.most();
        let first = at / most * most;
        let some = &self.list[first..self.list.len().min(first + most)];
        let shapes = some.iter().map(|photo| (self.about)(*photo).shape);
        let screen = self.screen.width / self.screen.height;
        let plan = Arc::new(Plan::new(kind, first, shapes, screen));
        self.plan = Some(plan.clone());
        plan
    }

    /// Hangs up a photo that's about to be up, and goes there.
    fn hang(&mut self, slide: &mut Slide, kind: Kind, at: usize, change: Change) {
        let (far, length) = (self.far.is_some(), slide.length);
        if let Change::Go(takes) = change
            && let Some(hung) = self.hung_mut()
        {
            slide.wall = Some(hung.number);
            return match far {
                true => hung.wall.stand_back(at, takes),
                false => hung.wall.go(at, takes, length),
            };
        }
        let plan = self.plan(kind, at);
        // A show begins with all of it.
        let begins = self.scene.is_empty() && !far;
        let mut wall = Wall::new(plan, at, (!far && !begins).then_some(length));
        if begins {
            wall.go(at, LONGEST, length);
        } else if self.scene.is_empty() {
            wall.arrive();
        }
        slide.wall = Some(self.turn);
        self.walls.push(Hung {
            number: self.turn,
            wall,
            photos: Vec::new(),
        });
        self.chosen = far.then_some(at);
    }

    /// The photo that's up stays, but it has another place on the wall now.
    fn hang_again(&mut self) {
        let Some(kind) = self.hung().map(|hung| hung.wall.plan.kind()) else {
            return;
        };
        let (at, plan, photo) = (self.at, self.plan(kind, self.at), self.photo());
        self.chosen = self.far.map(|_| at);
        if let Some(hung) = self.hung_mut() {
            hung.wall = hung.wall.again(plan, at);
            // The others come out of the dark.
            hung.photos.retain(|one| Some(one.slide.photo) == photo);
        }
    }

    /// Moves walls on, and the photos on them. Returns whether there's more to come.
    fn go_along(&mut self, seconds: f64, pictures: &mut Pictures) -> bool {
        // A wall stays until nobody sees it any more.
        let used = |hung: &Hung| self.scene.iter().any(|s| s.wall == Some(hung.number));
        let mut walls = std::mem::take(&mut self.walls);
        walls.retain(used);
        self.walls = walls;
        let rate = self.scene.last().map_or(1.0, |slide| slide.rate);
        let near = seconds * rate * self.pace.value() as f64;
        let mut moves = false;
        for hung in &mut self.walls {
            moves |= hung.wall.tick(seconds, near);
        }
        if self.hung().is_none() {
            return moves;
        }
        let places = self.around().into_iter().map(|at| (at as isize, at));
        let (places, up) = (places.collect(), self.at as isize);
        let chosen = self.chosen.filter(|_| self.far.is_some());
        let before = self.hung_mut().map(|hung| std::mem::take(&mut hung.photos));
        let mut photos = self.gather(before.unwrap_or_default(), places, up, seconds, pictures);
        for one in &mut photos {
            let to = (chosen == Some(one.place as usize)) as u8 as f64;
            let step = seconds / 0.15;
            moves |= one.raised != to || one.there < 1.0;
            one.raised += (to - one.raised).clamp(-step, step);
        }
        if let Some(hung) = self.hung_mut() {
            hung.photos = photos;
        }
        moves
    }

    /// Whether the wall is seen from afar, or will be.
    pub fn is_far(&self) -> bool {
        self.far.is_some()
    }

    /// Pauses and steps back from the wall, to see many photos.
    pub fn stand_back(&mut self) {
        if self.far.is_some() || self.choice.effect.wall().is_none() {
            return;
        }
        self.far = Some(self.playing);
        (self.playing, self.chosen) = (false, Some(self.at));
        self.pace.go(false);
        self.controls.go(false);
        let at = self.at;
        let kind = self.choice.effect.wall();
        // Otherwise, it's still to come.
        if let Some(hung) = self.hung_mut()
            && Some(hung.wall.plan.kind()) == kind
        {
            hung.wall.stand_back(at, 1.0);
            self.asked = None;
        }
    }

    /// Goes back to the photo that's up. It goes on, or stays as it was.
    pub fn come_back(&mut self, plays: bool) {
        let Some(played) = self.far.take() else {
            return;
        };
        let (at, length) = (self.at, (self.stays - self.stayed).max(0.0) + LONGEST);
        if let Some(hung) = self.hung_mut() {
            hung.wall.go(at, 1.0, length);
        }
        self.play(plays || played);
    }

    /// Goes to the photo that's chosen, and on from there if it played before.
    pub fn enter(&mut self) {
        match (self.far, self.chosen.filter(|at| *at != self.at)) {
            (Some(played), Some(at)) => {
                self.far = None;
                self.play(played);
                self.ask(at, 1, true);
            }
            _ => self.come_back(false),
        }
    }

    /// Chooses the photo beside the one that was chosen, seen from afar.
    pub fn step(&mut self, way: (i32, i32)) {
        let from = self.chosen.unwrap_or(self.at);
        let Some(hung) = self.hung_mut() else { return };
        let to = hung.wall.beside(from, way);
        hung.wall.show(to);
        self.chosen = Some(to);
    }

    /// Goes along the wall, back or on, by this part of what's seen of it. With more than all
    /// of that, it goes to the first photo or the last.
    pub fn leap(&mut self, way: f64, part: f64) {
        let high = self.screen.height / self.screen.width.max(1.0);
        let Some(hung) = self.hung_mut() else { return };
        let wall = &mut hung.wall;
        let to = if part > 1.0 {
            let (first, last) = wall.ends();
            let to = if way < 0.0 { first } else { last };
            wall.show(to);
            Some(to)
        } else {
            wall.scroll(match wall.plan.kind() {
                Kind::High => way * part * high,
                Kind::Long => way * part,
            });
            wall.middle()
        };
        self.chosen = to.or(self.chosen);
    }

    /// Steps back from a photo to where it began. Without that, there's nowhere to go.
    pub fn go_back(&mut self) -> bool {
        match (self.far, self.begins_far) {
            (Some(_), true) => return false,
            (Some(_), false) => self.come_back(false),
            (None, true) if self.hung().is_some() => {
                self.stand_back();
                self.far = Some(false);
            }
            _ => return false,
        }
        true
    }

    /// Goes up or down a wall, or along a long one, by these parts of the screen's width to
    /// the right and down.
    pub fn scroll(&mut self, (right, down): (f64, f64)) {
        if self.far.is_some()
            && let Some(hung) = self.hung_mut()
        {
            hung.wall.scroll(match hung.wall.plan.kind() {
                Kind::High => down,
                // A wheel only goes up and down.
                Kind::Long if right.abs() > down.abs() => right,
                Kind::Long => down,
            });
        }
    }

    /// Where somebody is along a long wall that they see from afar, and how much of it that
    /// is, with both parts from 0 to 1.
    pub fn along(&self) -> Option<(f64, f64)> {
        self.hung().filter(|_| self.far.is_some())?.wall.along()
    }

    /// Flies there.
    pub fn fly(&mut self, to: f64) {
        if let Some(hung) = self.hung_mut() {
            hung.wall.fly(to);
        }
    }

    /// The button of the mouse goes down. From afar, it can take the wall along.
    pub fn press(&mut self) {
        match self.far.is_some() {
            true => self.held_wall = Some(false),
            false => self.click(),
        }
    }

    /// And up again.
    pub fn let_go(&mut self) {
        match self.held_wall.take() {
            Some(false) => self.click(),
            Some(true) => {
                if let Some(hung) = self.hung_mut() {
                    hung.wall.roll();
                }
            }
            None => {}
        }
    }

    /// The button was let go of where nobody noticed.
    pub fn lose(&mut self) {
        self.held_wall = None;
    }

    /// Takes the wall along with the mouse, which went from one place to another.
    fn drag(&mut self, from: (f64, f64), to: (f64, f64)) {
        /// A hand isn't all still when it clicks, in parts of the screen.
        const STILL: f64 = 0.004;
        let Some(moved) = self.held_wall else { return };
        let (right, down) = (from.0 - to.0, from.1 - to.1);
        if !moved && right.hypot(down) < STILL {
            // It's measured from where the button went down.
            self.mouse = Some(from);
            return;
        }
        self.held_wall = Some(true);
        let high = self.screen.height / self.screen.width.max(1.0);
        if let Some(hung) = self.hung_mut() {
            hung.wall.scroll(match hung.wall.plan.kind() {
                Kind::High => down * high,
                Kind::Long => right,
            });
        }
    }

    /// A click: on a wall it steps back, or goes to a photo. Elsewhere, the show pauses or
    /// goes on.
    pub fn click(&mut self) {
        if self.far.is_some() {
            match self.under_mouse() {
                Some(at) => {
                    self.chosen = Some(at);
                    self.enter();
                }
                // There may be nowhere to go back to.
                None if self.begins_far => {}
                None => self.come_back(false),
            }
        } else if self.hung().is_some() {
            self.stand_back();
        } else {
            self.play(!self.playing);
        }
    }

    /// The photo on the wall that the mouse is on.
    fn under_mouse(&self) -> Option<usize> {
        let (x, y) = self.mouse?;
        // There may be something above the photos.
        let screen = self.screen;
        let (x, y) = (x * screen.width, y * (screen.y + screen.height));
        let middle = screen.middle();
        let wide = screen.width.max(1.0);
        let at = self
            .hung()?
            .wall
            .hit(((x - middle.0) / wide, (y - middle.1) / wide))?;
        Some(at).filter(|at| !self.broken.contains(&self.list[*at]))
    }

    fn too_soft(&self, photo: u32, picture: &Picture, slide: Option<&Slide>) -> bool {
        let longest = picture.full.0.max(picture.full.1) as f64;
        if picture.limited || picture.longest as f64 * 1.05 > longest {
            return false;
        }
        let next;
        let slide = match slide {
            Some(slide) => slide,
            None => {
                next = self.slide(photo, picture, self.film(photo));
                &next
            }
        };
        let shot = slide.shot(self.screen);
        // How large the original would be, of which the frame may be a part.
        let shown = shot.to.width.max(shot.from.width) / slide.size.0;
        longest * shown.min(1.0) > picture.longest as f64 * 1.2
    }

    fn slide(&self, photo: u32, picture: &Picture, film: Option<f64>) -> Slide {
        let Told { edit, .. } = (self.about)(photo);
        let (width, height) = edit.frame.size(picture.full);
        let effect = self.choice.effect;
        Slide {
            photo,
            edit,
            size: (width as f64, height as f64),
            // Enough moves already.
            effect: match film.is_some() && (effect.moves() || effect == Effect::Perspective) {
                true => Effect::Fade,
                false => effect,
            },
            subject: self.subjects.get(&photo).copied().flatten(),
            turn: self.turn,
            age: 0.0,
            length: self.choice.seconds + LONGEST,
            rate: 1.0,
            part: 1.0,
            offset: 0.0,
            film,
            waited: 0.0,
            backed: effect.is_mix() || effect == Effect::Perspective,
            deep: Glide::new(DEEPENS),
            pivot: None,
            wall: None,
            swung: -1.0,
        }
    }

    /// Whether it matters what the photos are of.
    fn looks(&self) -> bool {
        self.choice.effect.moves() || self.choice.is_deep()
    }

    /// A photo that will move soon, and who knows around what.
    pub fn curious(&self) -> Option<u32> {
        let mut ahead = self.ahead().filter(|_| self.looks());
        ahead.find(|photo| !self.subjects.contains_key(photo) && self.film(*photo).is_none())
    }

    pub fn know(&mut self, photo: u32, subject: Option<Subject>) {
        self.subjects.insert(photo, subject);
    }

    /// A photo that's here or comes soon, and nobody knows how near everything in it is.
    pub fn flat(&self) -> Option<u32> {
        let here = self.scene.last().map(|slide| slide.photo);
        let mut all = here
            .into_iter()
            .chain(self.ahead())
            .filter(|_| self.choice.is_deep());
        all.find(|photo| !self.reliefs.knows(*photo) && self.film(*photo).is_none())
    }

    /// Says how near everything in a photo is, if anybody can tell.
    pub fn deepen(&mut self, photo: u32, depth: Option<Depth>) {
        let here = self.scene.iter().map(|slide| slide.photo);
        let stay: Vec<u32> = here.chain(self.ahead()).collect();
        self.reliefs
            .know(photo, depth, |photo| stay.contains(&photo));
        for slide in self.scene.iter_mut().filter(|slide| slide.photo == photo) {
            slide.pivot = self.reliefs.near(photo, slide.middle());
        }
    }

    /// The mouse is at this place on the screen, with both parts from 0 to 1. Photos that
    /// have depth are seen from there, and so is a wall from afar.
    pub fn look(&mut self, (x, y): (f64, f64)) {
        let from = self.mouse.replace((x, y));
        if let Some(from) = from {
            self.drag(from, (x, y));
        }
        let eye = (2.0 * x - 1.0, 2.0 * y - 1.0);
        self.reliefs.look(eye.0, eye.1);
        for hung in &mut self.walls {
            hung.wall.look(eye);
        }
        if self.far.is_some() && self.held_wall != Some(true) {
            self.chosen = self.under_mouse().or(self.chosen);
        }
    }

    /// Moves everything on. Returns whether there's more to come right away.
    /// Otherwise [`wait`](Self::wait) says when.
    /// `screen` is where photos can be.
    pub fn tick(&mut self, seconds: f64, pictures: &mut Pictures, screen: Area) -> bool {
        // Something in motion doesn't jump. But in between, all time counts, and a video
        // doesn't wait for a frame that takes long.
        let plays = self.playing
            && self.change.is_none()
            && self.scene.last().is_some_and(|s| s.film.is_some());
        let seconds = if self.moving && !plays {
            seconds.min(0.1)
        } else {
            seconds
        };
        if self.screen != screen {
            self.screen = screen;
            self.backdrops.clear();
            self.plan = None;
            self.hang_again();
        }
        let mut moving = self.dark.tick(seconds);
        match self.phase {
            Phase::Opening if self.dark.value() == 1.0 => {
                self.phase = Phase::Playing;
                moving = true;
            }
            Phase::Closing => {
                moving = true;
                if !self.light.tick(seconds) {
                    self.phase = Phase::Leaving;
                    self.dark.go(false);
                }
            }
            Phase::Leaving if self.dark.is_off() => self.phase = Phase::Over,
            _ => {}
        }
        self.idle += seconds;
        #[cfg(feature = "shot")]
        {
            self.clock += seconds;
        }
        if self.idle >= IDLE && !self.held {
            self.controls.go(false);
        }
        moving |= self.controls.tick(seconds);
        if self.has_screen() {
            moving |= self.pace.tick(seconds) && !self.scene.is_empty();
            moving |= self.move_on(seconds, pictures);
        }
        self.moving = moving;
        moving
    }

    fn move_on(&mut self, seconds: f64, pictures: &mut Pictures) -> bool {
        let held_up = self.is_held_up(seconds, pictures);
        let (last, mut deepens) = (self.scene.len().saturating_sub(1), false);
        for slide in &mut self.scene {
            let has = self.carves && slide.film.is_none() && slide.pivot.is_some();
            slide
                .deep
                .go(has && self.choice.is_deep() && slide.effect.can_be_deep());
            deepens |= slide.deep.tick(seconds);
        }
        let leans = self.reliefs.tick(seconds);
        deepens |= leans && self.scene.iter().any(|slide| !slide.deep.is_off());
        for (i, slide) in self.scene.iter_mut().enumerate() {
            if !(held_up && i == last) {
                slide.age += seconds * slide.rate * self.pace.value() as f64;
            }
        }
        if let Some((change, since, _)) = &mut self.change {
            *since += seconds;
            if *since >= change.seconds() {
                self.change = None;
                self.scene.drain(..self.scene.len() - 1);
                (self.scene[0].offset, self.scene[0].swung) = (0.0, 0.0);
            }
        }
        if self.phase == Phase::Playing {
            for photo in self.ahead().collect::<Vec<_>>() {
                if pictures.failure(photo).is_some() {
                    self.broken.insert(photo);
                }
            }
            if self.playing && !self.scene.is_empty() {
                self.stayed += if held_up { 0.0 } else { seconds };
                if self.stayed >= self.stays - WHISKER && self.asked.is_none() {
                    match self.after(self.at) {
                        Some(next) => self.ask(next, 1, false),
                        None if self.once => self.stop(),
                        None => {}
                    }
                }
            }
            self.answer(seconds, pictures);
        }
        let lines_up = self.line_up(seconds, pictures) | self.go_along(seconds, pictures);
        self.change.is_some() || lines_up || deepens || self.is_moving()
    }

    /// Whether the video that's up isn't there yet. Somebody asked for it, so its time only
    /// begins with its first picture.
    fn is_held_up(&mut self, seconds: f64, pictures: &Pictures) -> bool {
        let Some(slide) = self.scene.last_mut() else {
            return false;
        };
        if slide.film.is_none() || pictures.is_lit(slide.photo) {
            return false;
        }
        slide.waited += seconds;
        if slide.waited > PATIENCE {
            // As a photo, just this once.
            slide.film = None;
            self.stays = self.choice.seconds;
        }
        slide.film.is_some()
    }

    /// Whether the photo that's up moves by itself.
    fn is_moving(&self) -> bool {
        let plays = |slide: &Slide| {
            slide
                .film
                .is_some_and(|film| film == 0.0 || slide.age < film)
        };
        let last = self.scene.last();
        !self.pace.is_off()
            && last.is_some_and(|slide| {
                let shot = slide.shot(self.screen);
                let goes = shot.from != shot.to || !slide.deep.is_off() || slide.wall.is_some();
                plays(slide) || goes && slide.age < slide.length
            })
    }

    /// Brings the photo that was asked for, if it can be shown.
    fn answer(&mut self, seconds: f64, pictures: &mut Pictures) {
        let Some(mut asked) = self.asked else { return };
        asked.waited += seconds;
        self.asked = Some(asked);
        let photo = self.list[asked.at];
        if self.broken.contains(&photo) {
            let next = match self.once {
                true => self.after(asked.at),
                false => self.beside(asked.at, asked.by),
            };
            self.asked = next.map(|at| Asked {
                at,
                waited: 0.0,
                ..asked
            });
            return;
        }
        let is_lit = pictures.is_lit(photo);
        let Some(picture) = pictures.get(photo) else {
            return;
        };
        let sharp = picture.detail >= Detail::Screen || picture.limited;
        let mut film = self.film(photo);
        let looked = film.is_some()
            || (!self.looks() || self.subjects.contains_key(&photo))
                && (!self.choice.is_deep() || self.reliefs.knows(photo));
        let late = asked.waited > PATIENCE;
        if late && !is_lit {
            // As a photo, just this once.
            film = None;
        }
        let there = sharp && (film.is_none() || is_lit);
        let ready = asked.now || (there || late) && (looked || asked.waited > GLANCE);
        if !ready {
            return;
        }
        let mut slide = self.slide(photo, picture, film);
        let developer = pictures.developer();
        self.carves |= developer.has_warm_reliefs();
        slide.pivot = self.reliefs.near(photo, slide.middle());
        slide
            .deep
            .jump(self.carves && self.choice.is_deep() && film.is_none() && slide.pivot.is_some());
        self.bring(slide, asked, developer);
    }

    fn bring(&mut self, mut slide: Slide, asked: Asked, developer: &Developer) {
        self.asked = None;
        let (mut change, stays) = self.direct(&slide, asked);
        // Nobody should wait for a shader.
        if let Change::Mix(seconds, mix, _) = change
            && !developer.is_warm(mix)
        {
            change = Change::Dissolve(seconds.min(1.0));
        }
        let mixes = matches!(self.change, Some((Change::Mix(..), ..)));
        if mixes && !matches!(change, Change::Mix(..) | Change::Cut) {
            change = Change::Mix(change.seconds(), Mix::Plain, false);
        }
        // Those that are here leave from where they are now.
        let now: Vec<_> = (0..self.scene.len())
            .map(|i| (self.part(i), self.offset(i), self.swing(i)))
            .collect();
        for (slide, now) in self.scene.iter_mut().zip(now) {
            (slide.part, slide.offset, slide.swung) = now;
        }
        self.scene.retain(|slide| slide.part > 0.004);
        // There are three prints of each photo.
        let extra = self.scene.len().saturating_sub(2);
        self.scene.drain(..extra);
        if let Change::Push(_, way) = change {
            let from = self.scene.last().map_or(0.0, |last| last.offset);
            slide.offset = from + way;
        }
        slide.length = stays + LONGEST;
        // A video doesn't begin again only because it's shown in another way.
        let same = self.scene.last().filter(|last| last.photo == slide.photo);
        let goes_on = same.filter(|_| slide.film.is_some());
        (slide.age, self.stayed) = goes_on.map_or((0.0, 0.0), |last| (last.age, self.stayed));
        self.stays = stays;
        if let Some(kind) = slide.effect.wall() {
            self.hang(&mut slide, kind, asked.at, change);
        }
        if mixes {
            // From here on, they're a picture.
            self.scene.clear();
        }
        self.before = if mixes { Before::Seen } else { Before::Drawn };
        self.change = Some((change, 0.0, slide.offset));
        self.scene.push(slide);
        self.at = asked.at;
        self.turn += 1;
    }

    /// Decides how a photo comes, and how long it stays.
    fn direct(&self, slide: &Slide, asked: Asked) -> (Change, f64) {
        let Choice {
            effect, seconds, ..
        } = self.choice;
        // Even a quick show is mostly photos.
        let up_to = |change: f64| change.min(seconds * 0.4);
        let Some(last) = self.scene.last() else {
            return (Change::Dissolve(0.6), self.stay(slide, None));
        };
        let same = last.photo == slide.photo;
        let way = if asked.by < 0 { -1.0 } else { 1.0 };
        let taken = |photo: u32| (self.about)(photo).taken;
        let apart = apart(taken(last.photo), taken(slide.photo));
        let moment = apart <= MOMENT && !same;
        let stays = self.stay(slide, if same { None } else { Some(apart) });
        let is_row = |slide: &Slide| slide.effect == Effect::CoverFlow;
        // Turning takes longer to follow than just going by.
        let push = |change: f64, asked_for: f64| {
            Change::Push(if asked.now { asked_for } else { up_to(change) }, way)
        };
        let change = match effect {
            // A row can't become a single photo, or the other way round.
            _ if is_row(last) != is_row(slide) => Change::Black(0.5),
            _ if last.effect.wall() != slide.effect.wall() => Change::Black(0.5),
            Effect::Wall(_) if !self.can_go(asked.at) => Change::Black(0.7),
            Effect::Wall(_) if asked.now => Change::Go(0.9),
            Effect::Wall(_) => Change::Go(up_to(LONGEST)),
            Effect::Cut => Change::Cut,
            _ if same && (effect == Effect::Slide || effect.way().is_some()) => {
                Change::Dissolve(0.3)
            }
            Effect::Slide => push(0.6, 0.35),
            Effect::CoverFlow => push(0.9, 0.45),
            Effect::Swing | Effect::Flip => push(1.1, 0.6),
            Effect::Cube => push(1.3, 0.7),
            Effect::Surprise | Effect::Mix(_) => {
                let mix = match effect {
                    Effect::Mix(mix) => mix,
                    // All of them come once before one comes again.
                    _ => Mix::ALL[(self.lucky + 7 * self.turn as usize) % Mix::ALL.len()],
                };
                let all = mix.seconds();
                let seconds = if asked.now { 0.6 * all } else { up_to(all) };
                Change::Mix(seconds, mix, way < 0.0)
            }
            // It goes around quickly, and nobody should miss that.
            Effect::Perspective => {
                let seconds = if asked.now { 0.8 } else { up_to(1.6) };
                Change::Mix(seconds, Mix::Plain, false)
            }
            _ if asked.now => Change::Dissolve(0.3),
            Effect::Fade => Change::Dissolve(up_to(1.0)),
            Effect::KenBurns => Change::Dissolve(up_to(1.3)),
            Effect::Automatic if moment => Change::Dissolve(up_to(0.5)),
            Effect::Automatic if apart <= OCCASION => Change::Dissolve(up_to(1.1)),
            Effect::Automatic => Change::Black(up_to(LONGEST)),
        };
        (change, stays)
    }

    /// Whether the camera can go along the wall to this photo.
    fn can_go(&self, at: usize) -> bool {
        let plan = self.plan.as_ref();
        self.hung()
            .zip(plan)
            .is_some_and(|(hung, plan)| Arc::ptr_eq(&hung.wall.plan, plan) && hung.wall.reaches(at))
    }

    /// How many seconds a photo is there, that long after the one before it was taken.
    fn stay(&self, slide: &Slide, apart: Option<i64>) -> f64 {
        let shape = slide.size.0 / slide.size.1;
        stay(
            self.choice,
            shape / (self.screen.width / self.screen.height),
            apart,
            slide.film,
        )
    }

    /// How much of the sound is that of a photo on screen, from 0 to 1.
    fn share(&self, slide: usize) -> f64 {
        let Some((change, since, _)) = self.change else {
            return 1.0;
        };
        let at = ease(since / change.seconds().max(1e-6));
        match slide + 1 == self.scene.len() {
            true => at,
            false => 1.0 - at,
        }
    }

    /// How much there is of a photo on screen, from 0 to 1.
    fn part(&self, slide: usize) -> f64 {
        let part = self.scene[slide].part;
        let Some((change, since, _)) = self.change else {
            return part;
        };
        let (leaving, coming) = change.parts(since / change.seconds().max(1e-6));
        match slide + 1 == self.scene.len() {
            true => coming,
            false => part * leaving,
        }
    }

    /// How far somebody is who goes around it, compared to where they'd be between two
    /// changes. They come from -1, and go to 1.
    fn swing(&self, slide: usize) -> f64 {
        let swung = self.scene[slide].swung;
        let Some((change, since, _)) = self.change else {
            return swung;
        };
        let at = (since / change.seconds().max(1e-6)).clamp(0.0, 1.0);
        match slide + 1 == self.scene.len() {
            true => swung * (1.0 - at).powi(2),
            false => swung + (1.0 - swung) * at.powi(2),
        }
    }

    /// How far to the right it is, in screens.
    fn offset(&self, slide: usize) -> f64 {
        let offset = self.scene[slide].offset;
        match self.change {
            Some((change @ Change::Push(..), since, way)) => {
                offset - way * ease(since / change.seconds())
            }
            _ => offset,
        }
    }

    /// Seconds until something happens by itself, if nothing moves now.
    pub fn wait(&self) -> Option<f64> {
        let hides = (self.controls.is_on() && !self.held).then_some(IDLE - self.idle);
        let next = self.playing && !self.scene.is_empty() && self.beside(self.at, 1).is_some();
        let next = match self.asked {
            // A picture that's done loading says so. This is for the patience.
            Some(_) => Some(0.25),
            None => next.then_some(self.stays - self.stayed),
        };
        let first = [hides, next].into_iter().flatten();
        first.reduce(f64::min).map(|seconds| seconds.max(0.0))
    }

    /// Draws what [`draw`](Self::draw) needs, which comes right after this.
    pub fn prepare(&mut self, developer: &Developer, pictures: &mut Pictures) {
        self.carve(developer, pictures);
        self.back_up(developer, pictures);
        let Some((Change::Mix(seconds, mix, back), since, _)) = self.change else {
            match &mut self.plates {
                Some(plates) if self.choice.effect.is_mix() => plates.rest(),
                // They're large.
                plates => *plates = None,
            }
            return;
        };
        let [.., width, height] = whole(self.screen);
        let size = (width as u32, height as u32);
        // A picture that's kept isn't drawn again in another size.
        let fits = |plates: &Plates| plates.size() == size || self.before != Before::Drawn;
        let plates = self.plates.take().filter(fits);
        let Some(mut plates) = plates.or_else(|| developer.plates(size).ok()) else {
            return;
        };
        let canvas = Canvas {
            screen: Area {
                x: 0.0,
                y: 0.0,
                width: plates.size().0 as f64,
                height: plates.size().1 as f64,
            },
            target: plates.size(),
        };
        if self.before == Before::Seen {
            // Before anything of it is drawn over.
            developer.keep(&mut plates);
            self.before = Before::Kept;
        }
        let last = self.scene.len() - 1;
        let mut fill = |after: bool, slides: Range<usize>| {
            developer.fill(&plates, after, |pass| {
                self.draw_some(pass, developer, pictures, canvas, slides, 1.0);
            });
        };
        fill(true, last..last + 1);
        if self.before == Before::Drawn {
            fill(false, 0..last);
        }
        let mixed = Mixed {
            mix,
            progress: (since / seconds.max(1e-6)) as f32,
            back,
            seed: self.turn as f32 * 7.31 % 89.0,
            light: self.light.value().powi(2),
        };
        developer.mix(&mut plates, mixed, whole(self.screen));
        self.plates = Some(plates);
    }

    /// Gives depth to the photos that are there, and to the next one.
    fn carve(&mut self, developer: &Developer, pictures: &mut Pictures) {
        self.carves |= developer.has_warm_reliefs();
        let here = self.scene.iter().filter(|slide| !slide.deep.is_off());
        let of = |slide: &Slide, now: bool| {
            let longest = slide.longest(self.screen);
            (slide.photo, slide.edit.clone(), longest, now)
        };
        let mut wanted: Vec<_> = here.map(|slide| of(slide, true)).collect();
        if self.carves
            && self.choice.is_deep()
            && let Some(next) = self.ahead().next()
            && self.film(next).is_none()
            && !wanted.iter().any(|one| one.0 == next)
            && let Some(picture) = pictures.get(next)
        {
            wanted.push(of(&self.slide(next, picture, None), false));
        }
        self.reliefs.carve(developer, pictures, &wanted);
    }

    /// Makes what's behind photos that don't fill the screen.
    fn back_up(&mut self, developer: &Developer, pictures: &mut Pictures) {
        // It's black until the shader is ready.
        if !developer.is_warm(Mix::Plain) {
            return;
        }
        let mut before = std::mem::take(&mut self.backdrops);
        for (i, slide) in self.scene.iter().enumerate().filter(|(_, s)| s.backed) {
            let frame = slide.shot(self.screen).frame;
            let fills = frame.width > self.screen.width - 1.0;
            let turns = slide.effect == Effect::Perspective;
            if !turns && fills && frame.height > self.screen.height - 1.0 {
                continue;
            }
            let time = self.time(i);
            let shape = (self.screen.width / self.screen.height) as f32;
            let make = || {
                let print = pictures.get(slide.photo)?.print(time)?;
                Some(developer.backdrop(print, &slide.edit, shape))
            };
            let key = (slide.photo, time);
            if let Some(backdrop) = before.remove(&key).or_else(make) {
                self.backdrops.insert(key, backdrop);
            }
        }
    }

    /// When one photo is there twice, each needs its own settings.
    fn time(&self, slide: usize) -> usize {
        let photo = self.scene[slide].photo;
        let before = self.scene[..slide].iter();
        before.filter(|other| other.photo == photo).count()
    }

    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        target: (u32, u32),
    ) {
        let screen = self.screen;
        if let Some((Change::Mix(..), ..)) = self.change
            && let Some(plates) = &self.plates
        {
            if scissor(pass, screen, target) {
                developer.draw_mixed(pass, plates);
            }
            return;
        }
        let light = (self.light.value() as f64).powi(2);
        let (canvas, all) = (Canvas { screen, target }, 0..self.scene.len());
        self.draw_some(pass, developer, pictures, canvas, all, light);
    }

    /// Draws some of what's there.
    fn draw_some(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        canvas: Canvas,
        slides: Range<usize>,
        light: f64,
    ) {
        let Canvas { screen, target } = canvas;
        for hung in &self.walls {
            let hangs = |i: &usize| self.scene[*i].wall == Some(hung.number);
            let sum: f64 = slides.clone().filter(hangs).map(|i| self.part(i)).sum();
            self.draw_wall(
                pass,
                developer,
                pictures,
                canvas,
                (hung, sum.min(1.0) * light),
            );
        }
        // What's nearer to its turn is also nearer to the eye.
        let mut order: Vec<usize> = slides.clone().collect();
        order.retain(|slide| self.scene[*slide].wall.is_none());
        order.sort_by(|a, b| self.offset(*b).abs().total_cmp(&self.offset(*a).abs()));
        let is_row = |slide: &Slide| slide.effect == Effect::CoverFlow;
        let row = slides.clone().rfind(|slide| is_row(&self.scene[*slide]));
        for i in order {
            let slide = &self.scene[i];
            let part = self.part(i) * light;
            if is_row(slide) {
                if row == Some(i) && part > 0.0 {
                    self.draw_row(pass, developer, pictures, canvas, (self.offset(i), part));
                }
                continue;
            }
            let Some(picture) = pictures.get(slide.photo).filter(|_| part > 0.0) else {
                continue;
            };
            let shot = slide.shot(screen);
            let time = self.time(i);
            let Some(print) = picture.print(time) else {
                continue;
            };
            let offset = self.offset(i);
            if let Some(way) = slide.effect.way().filter(|_| offset != 0.0) {
                // The other one that can be seen now.
                let others = slides.clone().filter(|other| *other != i);
                let other = others.min_by(|a, b| {
                    let far = |slide: usize| self.offset(slide).abs();
                    far(*a).total_cmp(&far(*b))
                });
                let wide = |slide: &Slide| slide.shot(screen).frame.width;
                let place = way.place(
                    canvas.place(shot.frame, 0.0),
                    other.map_or(shot.frame.width, |other| wide(&self.scene[other])),
                    offset,
                    screen,
                    target,
                    1.0,
                );
                let Some(place) = place.filter(|_| scissor(pass, screen, target)) else {
                    continue;
                };
                let part = part as f32;
                developer.draw(pass, print, &slide.edit, Place { part, ..place });
                continue;
            }
            let by = offset * screen.width;
            let frame = canvas.place(shot.frame, by);
            let turns = slide.effect == Effect::Perspective;
            if let Some(backdrop) = self.backdrops.get(&(slide.photo, time))
                && scissor(pass, screen, target)
            {
                let hole = match turns && !slide.deep.is_off() {
                    true => Area::default(),
                    false => frame,
                };
                let (area, hole) = (whole(screen), whole(hole));
                developer.draw_backdrop(pass, backdrop, area, hole, part as f32);
            }
            if !scissor(pass, if turns { screen } else { frame }, target) {
                continue;
            }
            let gone = slide.age / slide.length;
            let at = canvas.place(shot.at(gone), by);
            if let Some(pivot) = slide.pivot.filter(|_| !slide.deep.is_off()) {
                let stand = Stand {
                    turn: slide.turn,
                    part: gone,
                    pivot,
                    deep: slide.deep.value() as f64,
                    around: (slide.effect == Effect::Perspective).then(|| Around {
                        middle: slide.middle(),
                        swing: self.swing(i),
                        covers: self.part(i),
                    }),
                };
                let (which, part) = ((slide.photo, time), part as f32);
                let place = (at, screen, target);
                let drawn = self
                    .reliefs
                    .draw(pass, developer, which, place, part, stand);
                if drawn {
                    continue;
                }
            }
            let place = Place {
                part: part as f32,
                ..onto(at, target)
            };
            developer.draw(pass, print, &slide.edit, place);
        }
    }

    /// Draws the photos on a wall, and how much light there is for that.
    fn draw_wall(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        Canvas { screen, target }: Canvas,
        (hung, light): (&Hung, f64),
    ) {
        if light <= 0.0 || !scissor(pass, screen, target) {
            return;
        }
        // One that stands out may cover others.
        let mut all: Vec<&Beside> = hung.photos.iter().collect();
        all.sort_by(|a, b| a.raised.total_cmp(&b.raised));
        let mut drawn: HashMap<u32, usize> = HashMap::new();
        for one in all {
            let (slide, light) = (&one.slide, light * one.there.powi(2));
            let (at, shape) = (one.place as usize, slide.size.0 / slide.size.1);
            let place = hung
                .wall
                .place(at, shape, one.raised, screen, target, light);
            let (Some(place), Some(picture)) = (place, pictures.get(slide.photo)) else {
                continue;
            };
            let times = drawn.entry(slide.photo).or_default();
            if let Some(print) = picture.print(*times) {
                developer.draw(pass, print, &slide.edit, place);
            }
            *times += 1;
        }
    }

    /// Draws all photos that stand in a row: how far that is from where it's going to
    /// be, and how much light there is.
    fn draw_row(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        canvas: Canvas,
        (offset, light): (f64, f64),
    ) {
        let Canvas { screen, target } = canvas;
        if !scissor(pass, screen, target) {
            return;
        }
        let from = |one: &Beside| one.place as f64 + offset;
        let mut row: Vec<&Beside> = self.row.iter().collect();
        row.sort_by(|a, b| from(b).abs().total_cmp(&from(a).abs()));
        let mut drawn: HashMap<u32, usize> = HashMap::new();
        for one in row {
            let slide = &one.slide;
            let area = canvas.place(slide.shot(screen).frame, 0.0);
            let light = light * one.there.powi(2);
            let place = Way::Row.place(area, area.width, from(one), screen, target, light);
            let (Some(place), Some(picture)) = (place, pictures.get(slide.photo)) else {
                continue;
            };
            let times = drawn.entry(slide.photo).or_default();
            if let Some(print) = picture.print(*times) {
                developer.draw(pass, print, &slide.edit, place);
            }
            *times += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use pica_edit::{Gpu, Pixels};
    use pica_library::media::Opened;
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };

    const SCREEN: (f64, f64) = (1440.0, 900.0);

    fn screen() -> Area {
        Area {
            x: 0.0,
            y: 0.0,
            width: SCREEN.0,
            height: SCREEN.1,
        }
    }

    fn face(x: f64, y: f64, height: f64) -> Option<Subject> {
        Some(Subject {
            x,
            y,
            width: 0.1,
            height,
            people: true,
        })
    }

    #[test]
    fn photos_fill_their_frame_while_they_move() {
        let sizes = [
            (3000.0, 2000.0),
            (4000.0, 3000.0),
            (2000.0, 3000.0),
            (900.0, 1600.0),
            (1000.0, 1000.0),
            (12_000.0, 2000.0),
            (50.0, 40.0),
        ];
        let subjects = [None, face(0.05, 0.1, 0.2), face(0.85, 0.7, 0.2)];
        for size in sizes {
            for subject in subjects {
                for (effect, turn) in Effect::all().flat_map(|e| [(e, 0), (e, 1)]) {
                    let shot = Shot::new(size, SCREEN, effect, subject, (turn, 6.8));
                    let what = format!("{size:?} {effect:?} {turn} {subject:?} {shot:?}");
                    let inside = shot.frame.within(screen());
                    let gap =
                        (shot.frame.width - inside.width) + (shot.frame.height - inside.height);
                    assert!(gap < 1e-6, "{what}");
                    for part in [0.0, 0.3, 0.7, 1.0] {
                        let at = shot.at(part);
                        let seen = at.within(shot.frame);
                        let gap = (seen.width - shot.frame.width).abs()
                            + (seen.height - shot.frame.height).abs();
                        assert!(gap < 1e-6, "{what} {at:?}");
                        let shape = at.width / at.height / (size.0 / size.1);
                        assert!((shape - 1.0).abs() < 1e-6, "{what}");
                    }
                    assert_eq!(shot.from != shot.to, effect.moves(), "{what}");
                }
            }
        }
    }

    #[test]
    fn a_photo_is_shown_the_way_that_suits_it() {
        let shot = |size, subject| Shot::new(size, SCREEN, Effect::Automatic, subject, (0, 6.8));
        // One about as wide as the screen fills it. A tall one is shown whole.
        assert_eq!(shot((3000.0, 2000.0), None).frame, screen());
        let tall = shot((2000.0, 3000.0), None);
        assert!((tall.frame.width - 600.0).abs() < 1e-6 && tall.frame.height == 900.0);
        // No head is cut off, even if that means bars on both sides.
        let head = face(0.4, 0.02, 0.3);
        assert!(shot((4000.0, 3000.0), face(0.4, 0.4, 0.2)).frame == screen());
        assert!(shot((4000.0, 3600.0), head).frame.width < SCREEN.0);
        // A panorama goes by, up to what there is to see, at an even pace.
        let long = shot((12_000.0, 2000.0), face(0.8, 0.5, 0.2));
        assert!(long.frame == screen() && long.from.width == long.to.width);
        let (from, to) = (long.from.x, long.to.x);
        assert!((from - to - 0.68 * SCREEN.0).abs() < 1.0, "{long:?}");
        let middle = (SCREEN.0 / 2.0 - to) / long.to.width;
        assert!((middle - 0.85).abs() < 0.01, "{middle}");
        let half = long.at(0.5).x;
        assert!((half - (from + to) / 2.0).abs() < 1e-6);
        // Zooming in, a face stays where it is or comes closer to the middle.
        let near = shot((3000.0, 2000.0), face(0.7, 0.3, 0.2));
        let away = |photo: Area| (photo.x + 0.75 * photo.width - 720.0).abs();
        assert!(near.to.width > near.from.width && away(near.to) < away(near.from) + 1.0);
    }

    /// Photos of ten a second apart, in runs of four with a day between them.
    /// Photo 13 is broken, photos 18 and 19 have a light square right of the middle, those
    /// from 20 on are tall, and photos from 30 on are videos: photo 34 is one of 4 seconds.
    struct Room {
        developer: Arc<Developer>,
        pictures: Pictures,
        show: Slides,
        /// Nobody can tell yet how near things are.
        blind: bool,
    }

    fn is_square((x, y): (u32, u32)) -> bool {
        (40..50).contains(&x) && (15..25).contains(&y)
    }

    impl Room {
        fn new(list: Vec<u32>, at: usize, choice: Choice) -> Self {
            let format = wgpu::TextureFormat::Rgba8UnormSrgb;
            let developer = Arc::new(Developer::new(&Gpu::new().unwrap(), format));
            for mix in choice.effect.mixes() {
                developer.warm(mix);
            }
            developer.warm_reliefs();
            let open = |photo: u32, longest: Option<u32>| {
                if photo == 13 {
                    bail!("broken");
                }
                let squared = photo == 18 || photo == 19;
                let full = match photo {
                    20..30 => (30, 60),
                    _ if squared => (900, 600),
                    _ => (60, 40),
                };
                let color = [90, 20u8.wrapping_mul(photo as u8), 0];
                Ok(Opened {
                    pixels: Pixels::from_fn(full.0, full.1, |x, y| {
                        match squared && is_square((x / 15, y / 15)) {
                            true => [255; 3],
                            false => color,
                        }
                    }),
                    full,
                    original: longest.is_some(),
                    own: None,
                    scene: None,
                })
            };
            let about = |photo: u32| {
                let taken = photo as i64 * 1000 + (photo as i64 / 4) * 86_400_000;
                Told {
                    taken: Some(taken),
                    seconds: photo.checked_sub(30).map(f64::from),
                    ..Told::default()
                }
            };
            Self {
                pictures: Pictures::new(&developer, &Arc::default(), open, || {}),
                show: Slides::new(list, at, choice, 7, about),
                blind: false,
                developer,
            }
        }

        /// Lets time go by. Photos load without that taking any.
        fn pass(&mut self, seconds: f64) {
            for _ in 0..(seconds * 50.0).round() as usize {
                let wants = self.show.wants(&mut self.pictures);
                self.pictures.want(&wants, 100);
                let started = Instant::now();
                let done = |pictures: &mut Pictures| {
                    wants.iter().all(|(photo, detail)| {
                        let got = pictures.get(*photo).is_some_and(|p| p.detail >= *detail);
                        got || pictures.failure(*photo).is_some()
                    })
                };
                while !done(&mut self.pictures) {
                    assert!(started.elapsed() < Duration::from_secs(20), "never loaded");
                    self.pictures.receive();
                    thread::sleep(Duration::from_millis(1));
                }
                while let Some(photo) = self.show.curious() {
                    self.show.know(photo, None);
                }
                while let Some(photo) = self.show.flat().filter(|_| !self.blind) {
                    let near = |at: u32| is_square((at % 60, at / 60)) as u8 as f32;
                    let depth = Depth::new((60, 40), (0..2400).map(near).collect());
                    self.show.deepen(photo, depth);
                }
                self.show.tick(0.02, &mut self.pictures, screen());
            }
        }

        /// The colors at some places on the screen.
        fn look<const N: usize>(&mut self, places: [(usize, usize); N]) -> [[u8; 3]; N] {
            let picture = self.picture();
            places.map(|(x, y)| picture.at(x as u32, y as u32))
        }

        /// What's on the screen.
        fn picture(&mut self) -> Pixels {
            let size = (SCREEN.0 as u32, SCREEN.1 as u32);
            self.show.prepare(&self.developer, &mut self.pictures);
            let show = &self.show;
            let draw = |pass: &mut wgpu::RenderPass| {
                show.draw(pass, &self.developer, &mut self.pictures, size);
            };
            self.developer.picture(size, draw).unwrap()
        }

        /// What's up after each second.
        fn watch(&mut self, seconds: usize) -> Vec<u32> {
            let one = |_| {
                self.pass(1.0);
                self.show.photo().unwrap_or(0)
            };
            (0..seconds).map(one).collect()
        }
    }

    /// Where the light square begins, in the middle of the screen.
    fn light(room: &mut Room) -> i32 {
        let picture = room.picture();
        let found = (0..picture.width).find(|x| picture.at(*x, 450)[2] > 128);
        found.expect("it's there") as i32
    }

    /// The same again and again while time goes by.
    fn lights(room: &mut Room, count: usize, seconds: f64) -> Vec<i32> {
        let next = |_| {
            room.pass(seconds);
            light(room)
        };
        (0..count).map(next).collect()
    }

    fn choice(effect: Effect) -> Choice {
        Choice {
            effect,
            seconds: 3.0,
            shuffled: false,
            deep: false,
        }
    }

    #[test]
    fn photos_follow_each_other_in_a_circle() {
        let mut room = Room::new(vec![11, 12, 13, 14], 1, choice(Effect::Fade));
        room.pass(0.2);
        assert_eq!((room.show.photo(), room.show.phase), (None, Phase::Opening));
        // It gets dark first, which takes 0.25 s. The broken one is left out.
        room.pass(0.2);
        let seen = room.watch(12);
        assert_eq!(seen, [12, 12, 14, 14, 14, 11, 11, 11, 12, 12, 12, 14]);

        // Paused, it stays, but can still be moved on by hand.
        room.show.play(false);
        assert_eq!(room.watch(5), [14; 5]);
        room.show.go(-1);
        assert_eq!(room.watch(2), [12; 2]);
        // Twice in a row is two photos on.
        room.show.go(1);
        room.show.go(1);
        assert_eq!(room.watch(1), [11]);
        assert!(!room.show.moving && room.show.scene.len() == 1);
        assert_eq!(room.show.place(), (1, 4));

        // Over in two steps: the photo fades, then the app comes back.
        room.show.stop();
        assert!(room.show.has_screen());
        room.pass(0.3);
        assert!(!room.show.has_screen() && room.show.phase == Phase::Leaving);
        room.pass(0.3);
        assert_eq!(room.show.phase, Phase::Over);
    }

    #[test]
    fn what_comes_next_depends_on_when_it_was_taken() {
        let mut room = Room::new(vec![8, 9, 15, 16], 0, choice(Effect::Automatic));
        room.pass(0.7);
        assert_eq!(room.show.photo(), Some(8));
        // Of the same moment, so it's soon followed by the next, on another day.
        wait_for(&mut room, 9);
        let change = |room: &Room| room.show.change.unwrap().0;
        assert_eq!(change(&room), Change::Dissolve(0.5));
        let stayed = wait_for(&mut room, 15);
        assert!((stayed - 1.8).abs() < 0.05, "{stayed}");
        let Change::Black(seconds) = change(&room) else {
            panic!("{:?}", change(&room));
        };
        assert!((seconds - 1.2).abs() < 1e-9);
        // In the middle of that, it's dark.
        room.pass(0.54);
        let light: f64 = (0..2).map(|slide| room.show.part(slide)).sum();
        assert!(light < 0.01, "{light}");
        // By hand, it doesn't take as long.
        room.show.go(1);
        room.pass(0.02);
        assert_eq!(change(&room), Change::Dissolve(0.3));
    }

    #[test]
    fn a_change_can_be_cut_short_without_a_jump() {
        // Those that change all of the screen go on from a picture of it.
        let plain = |effect: &Effect| !effect.is_mix() && *effect != Effect::Perspective;
        for effect in Effect::all().filter(plain) {
            let mut room = Room::new((1..9).collect(), 0, choice(effect));
            room.pass(2.0);
            let look = |room: &Room| -> Vec<(u32, f64, f64)> {
                let one = |(i, slide): (usize, &Slide)| {
                    (slide.photo, room.show.part(i), room.show.offset(i))
                };
                room.show.scene.iter().enumerate().map(one).collect()
            };
            // Forward, forward and back, each before the last one is done.
            for by in [1, 1, -1, -1, 1] {
                let before = look(&room);
                room.show.go(by);
                room.pass(0.02);
                let after = look(&room);
                // One that comes back while it leaves is there twice.
                let all = |looks: &[(u32, f64, f64)], photo| -> f64 {
                    let same = looks.iter().filter(|look| look.0 == photo);
                    same.map(|look| look.1).sum()
                };
                for (photo, _, offset) in &after {
                    let (was, is) = (all(&before, *photo), all(&after, *photo));
                    let goes_by = effect == Effect::Slide || effect.way().is_some();
                    let fades = !goes_by && effect != Effect::Cut;
                    assert!(
                        !fades || (is - was).abs() < 0.1,
                        "{effect:?} {is} was {was}"
                    );
                    if goes_by {
                        let near = |look: &(u32, f64, f64)| (look.2 - offset).abs();
                        let old = before.iter().filter(|look| look.0 == *photo).map(near);
                        let last = before.last().unwrap();
                        let new = near(&(0, 0.0, last.2 + by as f64));
                        let jump = old.fold(new, f64::min);
                        assert!(jump < 0.2, "{photo} jumped {jump}");
                    }
                }
                room.pass(0.1);
            }
            room.pass(0.8);
            assert_eq!(look(&room), [(2, 1.0, 0.0)]);
        }
    }

    #[test]
    fn shuffled_photos_all_come_once() {
        let shuffled = Choice {
            shuffled: true,
            ..choice(Effect::Cut)
        };
        let given: Vec<u32> = (0..100).collect();
        let mut show = Slides::new(given.clone(), 40, shuffled, 3, |_| Default::default());
        assert_eq!((show.list[0], show.at), (40, 0));
        let mut sorted = show.list.clone();
        assert_ne!(show.list[1..], given[1..]);
        sorted.sort();
        assert_eq!(sorted, given);
        // Back in order, it goes on from the same photo.
        show.at = 5;
        let photo = show.list[5];
        show.choose(choice(Effect::Cut));
        assert_eq!((show.list[show.at], show.list == given), (photo, true));
    }

    #[test]
    fn nothing_is_drawn_while_nothing_moves() {
        let mut room = Room::new(vec![1, 2, 3], 0, choice(Effect::Fade));
        room.pass(2.0);
        assert_eq!(room.show.photo(), Some(1));
        assert!(!room.show.moving);
        // Until it's time for the next one, or for the controls to go.
        let next = room.show.wait().unwrap();
        assert!((next - (room.show.stays - room.show.stayed)).abs() < 1e-9 && next > 1.0);
        room.show.play(false);
        room.pass(1.0);
        let hides = room.show.wait().unwrap();
        assert!((hides - 1.5).abs() < 0.01, "{hides}");
        room.pass(2.0);
        assert!(!room.show.controls.is_on() && room.show.wait().is_none());
        // One long wait isn't cut short, and brings one photo.
        room.show.play(true);
        room.pass(3.0);
        let (at, stays) = (room.show.at, room.show.stays);
        room.show.tick(stays, &mut room.pictures, screen());
        room.pass(0.1);
        assert_eq!(room.show.at, (at + 1) % 3);
        // Only the ones that move have to be drawn all the time.
        let mut room = Room::new(vec![1, 2, 3], 0, choice(Effect::KenBurns));
        room.pass(2.5);
        assert!(room.show.moving);
        room.show.play(false);
        room.pass(3.0);
        assert!(!room.show.moving);
    }

    /// Lets time go by until a photo comes, and tells how much that was.
    fn wait_for(room: &mut Room, photo: u32) -> f64 {
        for tick in 0..1000 {
            room.pass(0.02);
            if room.show.photo() == Some(photo) {
                return tick as f64 * 0.02;
            }
        }
        panic!("never came to {photo}");
    }

    #[test]
    fn videos_stay_for_as_long_as_they_are() {
        let mut room = Room::new(vec![1, 34, 31, 45, 2], 0, choice(Effect::KenBurns));
        // The first one isn't there in time, so the photo before it stays.
        room.pass(5.0);
        assert_eq!(room.show.photo(), Some(1));
        let next = Film {
            photo: 34,
            at: 0.0,
            plays: false,
            loud: 0.0,
        };
        assert_eq!(room.show.films(), [next, Film { photo: 31, ..next }]);
        room.pictures.light(34);
        room.pictures.light(31);
        room.pass(0.04);
        assert_eq!(room.show.photo(), Some(34));
        // It gets louder as it comes, and its frame stands still.
        room.pass(0.3);
        let film = room.show.films()[0];
        assert!(film.plays && (0.05..0.5).contains(&film.loud), "{film:?}");
        assert!((film.at - 0.3).abs() < 0.05, "{film:?}");
        room.pass(1.7);
        let film = room.show.films()[0];
        assert!(film.loud == 1.0 && (film.at - 2.0).abs() < 0.05, "{film:?}");
        let shot = room.show.scene[0].shot(screen());
        assert!(shot.from == shot.to && room.show.moving);
        // A pause is one for the video, too.
        room.show.play(false);
        room.pass(1.0);
        let paused = room.show.films()[0];
        assert!(!paused.plays && paused.loud == 0.0);
        room.pass(1.0);
        assert!(room.show.films()[0] == paused && !room.show.moving);
        room.show.play(true);
        let left = wait_for(&mut room, 31);
        assert!((1.5..2.1).contains(&left), "{left}");
        // Both are there for a moment, and nobody needs to hear the one that leaves.
        room.pictures.light(45);
        room.pass(1.0);
        let loud: Vec<_> = room
            .show
            .films()
            .iter()
            .map(|f| (f.photo, f.loud))
            .collect();
        assert!(
            matches!(loud[..2], [(31, new), (34, old)] if new > old),
            "{loud:?}"
        );
        // A very short one can still be seen, and a long one doesn't take forever.
        let stayed = 1.0 + wait_for(&mut room, 45);
        assert!((stayed - 2.0).abs() < 0.06, "{stayed}");
        let stayed = wait_for(&mut room, 2);
        assert!((stayed - 9.0).abs() < 0.06, "{stayed}");
    }

    #[test]
    fn videos_keep_their_pace_where_frames_take_long() {
        let mut room = Room::new(vec![34, 2], 0, choice(Effect::KenBurns));
        room.pictures.light(34);
        wait_for(&mut room, 34);
        room.pass(1.5);
        let before = room.show.films()[0].at;
        for _ in 0..4 {
            room.show.tick(0.3, &mut room.pictures, screen());
        }
        let passed = room.show.films()[0].at - before;
        assert!((passed - 1.2).abs() < 0.01, "{passed}");
        // A change doesn't jump, and neither do photos.
        wait_for(&mut room, 2);
        let age = |room: &Room| room.show.scene.last().unwrap().age;
        let before = age(&room);
        room.show.tick(0.3, &mut room.pictures, screen());
        let passed = age(&room) - before;
        assert!((passed - 0.1).abs() < 0.01, "{passed}");
    }

    #[test]
    fn a_video_that_is_not_there_has_time_until_it_is() {
        let mut room = Room::new(vec![34, 1, 36], 1, choice(Effect::Fade));
        room.pass(1.0);
        // Somebody wants to see it now, so there's its picture.
        room.show.go(1);
        room.pass(2.0);
        let film = room.show.films()[0];
        assert!(
            (film.photo, film.at, film.plays) == (36, 0.0, true),
            "{film:?}"
        );
        room.pictures.light(36);
        room.pass(2.0);
        assert!((room.show.films()[0].at - 2.0).abs() < 0.05);
        // Shown in another way, it still goes on.
        room.show.choose(choice(Effect::Cube));
        room.pass(0.5);
        let films = room.show.films();
        let film = films.iter().find(|film| film.photo == 36).unwrap();
        assert!((film.at - 2.5).abs() < 0.05, "{films:?}");
        // The next one never comes. That's a photo then, after a while.
        room.pass(3.6);
        assert_eq!(room.show.photo(), Some(36));
        let waited = wait_for(&mut room, 34);
        assert!((9.5..10.5).contains(&waited), "{waited}");
        assert!((wait_for(&mut room, 1) - 3.0).abs() < 0.06);

        // One that's known to be broken is a photo from the start.
        let mut room = Room::new(vec![1, 34, 2], 0, choice(Effect::KenBurns));
        room.pass(1.0);
        room.show.stand_still(34);
        assert!(room.show.films().is_empty());
        wait_for(&mut room, 34);
        let shot = room.show.scene[1].shot(screen());
        assert_ne!(shot.from, shot.to);
        assert!((wait_for(&mut room, 2) - 3.0).abs() < 0.06);
    }

    #[test]
    fn a_show_of_broken_photos_ends() {
        let mut room = Room::new(vec![13, 13], 0, choice(Effect::Fade));
        room.pass(0.6);
        assert!(room.show.is_hopeless() && room.show.photo().is_none());
        let mut room = Room::new(vec![1, 2], 0, choice(Effect::Fade));
        room.pass(1.0);
        room.show.drop_photo();
        room.pass(1.0);
        assert!(!room.show.is_hopeless() && room.show.photo() == Some(2));
        room.show.drop_photo();
        assert!(room.show.is_hopeless());
    }

    #[test]
    fn photos_stand_in_a_row() {
        // In the middle, on both sides, below it on the floor, and in the corner.
        const PLACES: [(usize, usize); 5] =
            [(720, 400), (240, 400), (1200, 400), (720, 735), (10, 10)];
        let mut room = Room::new((1..=12).collect(), 4, choice(Effect::CoverFlow));
        room.pass(2.0);
        assert_eq!(room.show.photo(), Some(5));
        let [middle, left, right, floor, corner] = room.look(PLACES);
        assert_eq!((middle, corner), ([90, 100, 0], [0; 3]));
        // The others are there, too, in less light, and so is the floor.
        let is_photo = |[red, green, _]: [u8; 3], photo: u8| {
            let green = green as f32 / red as f32 * 90.0 / 20.0;
            (30..80).contains(&red) && (green - photo as f32).abs() < 0.5
        };
        assert!(
            is_photo(left, 4) && is_photo(right, 6),
            "{left:?} {right:?}"
        );
        assert!(is_photo(floor, 5), "{floor:?}");
        assert!(!room.show.moving);

        // All of them move on together. In between, two share the middle.
        room.show.go(1);
        room.pass(0.24);
        let [left, right] = room.look([(560, 400), (880, 400)]);
        assert!(left[1] < 100 && right[1] > 100, "{left:?} {right:?}");
        room.pass(1.0);
        let [middle, left, ..] = room.look(PLACES);
        assert_eq!(middle, [90, 120, 0]);
        assert!(is_photo(left, 5), "{left:?}");

        // Another effect starts in the dark, and then has the screen for itself.
        room.show.choose(choice(Effect::Cube));
        room.pass(0.02);
        assert!(matches!(room.show.change, Some((Change::Black(_), ..))));
        room.pass(0.2);
        let dark = room.look(PLACES);
        assert!(dark.iter().all(|[red, ..]| *red < 30), "{dark:?}");
        room.pass(1.0);
        let [middle, left, right, ..] = room.look(PLACES);
        assert_eq!([middle, left, right], [[90, 120, 0]; 3]);
        assert!(room.show.row.is_empty());

        // Few photos are there up to three times. One that's broken isn't.
        let mut room = Room::new(vec![1, 13, 2], 0, choice(Effect::CoverFlow));
        room.pass(2.0);
        let row = room.show.row.iter().map(|one| (one.place, one.slide.photo));
        let mut row: Vec<_> = row.collect();
        row.sort();
        assert_eq!(row, [(-2, 1), (-1, 2), (0, 1), (1, 2), (2, 1)]);
        let [middle, left, right, ..] = room.look(PLACES);
        assert_eq!(middle, [90, 20, 0]);
        assert!(
            is_photo(left, 2) && is_photo(right, 2),
            "{left:?} {right:?}"
        );
    }

    #[test]
    fn photos_hang_on_a_wall() {
        const MIDDLE: (usize, usize) = (720, 450);
        let is = |[red, green, _]: [u8; 3], photo: u8| {
            red > 20 && (green as f32 / red as f32 * 4.5 - photo as f32).abs() < 0.4
        };
        let mut room = Room::new((1..=12).collect(), 4, choice(Effect::Wall(Kind::High)));
        // It begins with all of them, and goes to the first.
        room.pass(0.9);
        let picture = room.picture();
        let some = (0..90 * 144).map(|i| picture.at(i % 144 * 10 + 5, i / 144 * 10 + 5));
        let some: Vec<_> = some.collect();
        for photo in 1..=12 {
            assert!(
                some.iter().any(|color| is(*color, photo)),
                "{photo} isn't there"
            );
        }
        room.pass(1.5);
        assert_eq!(room.look([MIDDLE]), [[90, 100, 0]]);

        // The next one comes by itself, and both are seen on the way.
        room.pass(1.5);
        assert!(matches!(room.show.change, Some((Change::Go(_), ..))));
        assert_eq!(room.show.photo(), Some(6));
        let picture = room.picture();
        let row: Vec<_> = (0..1440).map(|x| picture.at(x, 450)).collect();
        assert!(row.iter().any(|c| is(*c, 5)) && row.iter().any(|c| is(*c, 6)));
        room.pass(1.0);
        assert_eq!(room.look([MIDDLE]), [[90, 120, 0]]);

        // A click steps back. Another one goes to the photo that's there, and on from that.
        room.show.look((0.5, 0.5));
        room.show.click();
        room.pass(1.5);
        assert!(room.show.is_far() && !room.show.is_playing() && !room.show.moving);
        assert_eq!(room.show.photo(), Some(6));
        let picture = room.picture();
        let find = |photo: u8| {
            let mut places = (0..900 * 1440).map(|i| (i % 1440, i / 1440));
            let inside = |(x, y): (u32, u32)| {
                [(0, 0), (40, 0), (0, 40), (40, 40)].iter().all(|(a, b)| {
                    x + a < 1440 && y + b < 900 && is(picture.at(x + a, y + b), photo)
                })
            };
            places
                .find(|place| inside(*place))
                .map(|(x, y)| (x + 20, y + 20))
        };
        let (x, y) = find(9).expect("9 isn't there");
        let (six, before) = (find(6).unwrap(), picture.at(x, y));
        room.show.look((x as f64 / SCREEN.0, y as f64 / SCREEN.1));
        room.pass(1.0);
        // The one below the mouse stands out, and the wall leans to it.
        let (tilted, six) = (room.picture(), picture.at(six.0, six.1));
        assert!(
            tilted.at(x, y)[0] > before[0] + 5 && is(six, 6),
            "{before:?}"
        );
        assert!(tilted.rgba != picture.rgba);
        room.show.click();
        room.pass(1.5);
        assert!(!room.show.is_far() && room.show.is_playing());
        assert_eq!(room.show.photo(), Some(9));
        assert_eq!(room.look([MIDDLE]), [[90, 180, 0]]);

        // With the keys, and back to where it was.
        room.show.stand_back();
        room.show.step((1, 0));
        room.show.step((-1, 0));
        room.show.step((0, -1));
        assert!(room.show.chosen.is_some_and(|at| at != 8));
        room.show.come_back(false);
        room.pass(1.2);
        assert_eq!(room.show.photo(), Some(9));
        assert!(room.show.is_playing());

        // In another order, the one that's up stays, and the others come out of the dark.
        room.show.choose(Choice {
            shuffled: true,
            ..choice(Effect::Wall(Kind::High))
        });
        room.pass(0.02);
        assert_eq!(room.look([MIDDLE]), [[90, 180, 0]]);
        let hung = room.show.hung().unwrap();
        assert!(
            hung.photos
                .iter()
                .all(|one| one.there < 0.2 || one.slide.photo == 9)
        );

        // Another effect starts in the dark, and nothing of the wall is left then.
        room.show.choose(choice(Effect::Fade));
        room.pass(0.24);
        assert!(room.look([MIDDLE])[0][0] < 30);
        room.pass(1.0);
        assert_eq!(room.look([MIDDLE]), [[90, 180, 0]]);
        assert!(room.show.walls.is_empty());
    }

    #[test]
    fn somebody_looks_around_on_a_long_wall() {
        let list: Vec<u32> = (1..=12).chain(14..=17).collect();
        let long = choice(Effect::Wall(Kind::Long));
        let mut room = Room::new(list, 0, long);
        let show = std::mem::replace(
            &mut room.show,
            Slides::new(Vec::new(), 0, long, 7, |_| Told::default()),
        );
        room.show = show.looking_around();
        // It comes along the wall, and then nothing goes on by itself.
        room.pass(0.5);
        let coming = room.picture();
        assert!(room.show.moving);
        room.pass(3.0);
        assert!(room.show.is_far() && !room.show.is_playing() && !room.show.moving);
        assert!(apart(&coming, &room.picture()) > 1.0);
        let is = |[red, green, _]: [u8; 3], photo: u8| {
            red > 20 && (green as f32 / red as f32 * 4.5 - photo as f32).abs() < 0.4
        };
        // The first three are below each other, and the last one is seen in the floor.
        let places = [(200, 160), (200, 400), (200, 620), (200, 740), (200, 880)];
        let [one, two, three, below, nothing] = room.look(places);
        assert!(
            is(one, 1) && is(two, 2) && is(three, 3),
            "{one:?} {two:?} {three:?}"
        );
        assert!(below[0] > 2 && below[0] < three[0] / 2, "{below:?}");
        assert_eq!(nothing, [0; 3]);

        // A hand takes it along, and it goes on for a moment once it's let go of.
        let along = |room: &Room| room.show.along().unwrap().0;
        assert_eq!(along(&room), 0.0);
        room.show.look((0.8, 0.5));
        room.show.press();
        for step in 1..=10 {
            room.show.look((0.8 - 0.02 * step as f64, 0.5));
            room.pass(0.02);
        }
        let held = along(&room);
        room.show.let_go();
        room.pass(2.0);
        assert!(
            held > 0.05 && along(&room) > held + 0.05,
            "{held} {}",
            along(&room)
        );
        assert!(room.show.is_far());
        room.show.fly(0.0);
        room.pass(2.0);

        // One that trembles still clicks.
        room.show.look((200.0 / SCREEN.0, 400.0 / SCREEN.1));
        room.show.press();
        room.show.look((201.0 / SCREEN.0, 400.0 / SCREEN.1));
        assert_eq!(room.show.meant(), Some(2));
        room.show.let_go();
        room.pass(1.5);
        assert!(!room.show.is_far() && !room.show.is_playing());
        assert_eq!(room.show.photo(), Some(2));
        assert_eq!(room.look([(720, 450)]), [[90, 40, 0]]);

        // Back to the wall, where it began, and from there it's out.
        assert!(room.show.go_back() && room.show.is_far());
        room.pass(1.5);
        room.show.leap(1.0, f64::MAX);
        assert_eq!(room.show.meant(), Some(17));
        room.pass(3.0);
        assert_eq!(along(&room), 1.0);
        assert!(!room.show.go_back());
        // There's nothing in the corner to go to.
        room.show.look((0.01, 0.01));
        room.show.press();
        room.show.let_go();
        assert!(room.show.is_far());
        // Or it plays, from the one that stands out.
        room.show.play(true);
        room.pass(1.5);
        assert!(room.show.is_playing() && !room.show.is_far());
        assert_eq!(room.show.photo(), Some(17));

        // From one wall to the other, and back from it at once.
        room.show.choose(choice(Effect::Wall(Kind::High)));
        room.pass(2.0);
        assert_eq!(room.show.along(), None);
        room.show.choose(long);
        room.show.stand_back();
        room.pass(3.0);
        assert!(room.show.is_far() && room.show.along().is_some());
        assert_eq!(room.show.walls.len(), 1);
    }

    #[test]
    fn a_wall_goes_on_without_what_is_gone() {
        // One of them is broken, and the last is followed by the first.
        let mut room = Room::new(vec![1, 13, 2, 3], 3, choice(Effect::Wall(Kind::High)));
        room.pass(2.5);
        room.show.go(1);
        room.pass(1.5);
        assert_eq!(room.show.photo(), Some(1));
        room.show.go(1);
        room.pass(1.5);
        assert_eq!(room.show.photo(), Some(2));
        let there = room.show.hung().unwrap().photos.iter();
        assert!(there.clone().all(|one| one.slide.photo != 13));
        // Others take their place.
        room.show.set_list(vec![4, 5, 6], 1);
        room.pass(1.5);
        assert_eq!(room.show.photo(), Some(5));
        assert_eq!(room.look([(720, 450)]), [[90, 100, 0]]);
        assert_eq!(room.show.walls.len(), 1);
        let there = room.show.hung().unwrap().photos.iter();
        assert!(there.clone().all(|one| (4..=6).contains(&one.slide.photo)));
        // In one that ends, it comes to an end.
        let about = |_: u32| Told::default();
        room.show = Slides::once(vec![1, 2], choice(Effect::Wall(Kind::High)), 7, about);
        room.pass(11.0);
        assert!(room.show.phase >= Phase::Leaving);
    }

    #[test]
    fn photos_turn_in_space() {
        for effect in [Effect::Swing, Effect::Cube, Effect::Flip] {
            let mut room = Room::new((1..=12).collect(), 4, choice(effect));
            room.pass(2.0);
            let places = [(300, 450), (1140, 450), (30, 450)];
            let still = room.look(places);
            assert_eq!(still[..2], [[90, 100, 0]; 2], "{effect:?}");
            room.show.go(1);
            room.pass(0.24);
            // The last one is still there and has turned away from the right, or from
            // the left if the next one is on the other side of it.
            let turning = room.look(places);
            assert_ne!(turning, still, "{effect:?}");
            room.pass(1.0);
            assert_eq!(room.look(places)[..2], [[90, 120, 0]; 2], "{effect:?}");
            assert!(!room.show.moving);
        }
        // Both can be seen on a cube.
        let mut room = Room::new((1..=12).collect(), 4, choice(Effect::Cube));
        room.pass(2.0);
        room.show.go(1);
        room.pass(0.36);
        let [left, right] = room.look([(400, 450), (1040, 450)]);
        let share = |[red, green, _]: [u8; 3]| green as f32 / red as f32;
        assert!((share(left) - 100.0 / 90.0).abs() < 0.05, "{left:?}");
        assert!((share(right) - 120.0 / 90.0).abs() < 0.05, "{right:?}");
    }
    #[test]
    fn every_effect_can_be_found() {
        let names: HashSet<_> = Effect::all().map(Effect::name).collect();
        assert_eq!(names.len(), Effect::all().count());
        assert_eq!(names.len(), 13 + Mix::ALL.len());
        let mut effect = Effect::default();
        for other in Effect::all() {
            assert_eq!(effect, other);
            assert!(Effect::GROUPS[other.group()].1.contains(&other));
            effect = effect.beside(1);
        }
        assert_eq!(effect, Effect::default());
        assert_eq!(effect.beside(-1).beside(1), effect);
    }

    /// How far two pictures are from each other on average.
    fn apart(a: &Pixels, b: &Pixels) -> f64 {
        let each = a.rgba.iter().zip(&b.rgba);
        let sum: u64 = each.map(|(a, b)| a.abs_diff(*b) as u64).sum();
        sum as f64 / a.rgba.len() as f64
    }

    #[test]
    fn all_of_the_screen_becomes_the_next_photo() {
        let places = [(5, 5), (720, 450), (1435, 895)];
        for mix in Mix::ALL {
            let mut room = Room::new((1..=9).collect(), 1, choice(Effect::Mix(mix)));
            room.pass(1.5);
            assert_eq!(room.look(places), [[90, 40, 0]; 3], "{mix:?}");
            // By itself, it takes its time.
            wait_for(&mut room, 3);
            let (change, ..) = room.show.change.unwrap();
            let Change::Mix(seconds, _, false) = change else {
                panic!("{change:?}");
            };
            assert!((seconds - 1.2).abs() < 1e-9, "{mix:?} {seconds}");
            room.pass(1.3);
            assert_eq!(room.look(places), [[90, 60, 0]; 3], "{mix:?}");

            // Somebody goes on, and changes their mind in the middle of it, twice.
            let last = room.picture();
            room.show.go(1);
            room.pass(0.4);
            let mut before = room.picture();
            assert!(apart(&before, &last) > 0.1, "{mix:?}");
            for by in [-1, 1] {
                room.show.go(by);
                room.pass(0.02);
                let after = room.picture();
                assert!(apart(&before, &after) < 1.0, "{mix:?} jumped");
                assert_eq!(room.show.before, Before::Kept);
                assert_eq!(room.show.scene.len(), 1);
                room.pass(0.3);
                before = room.picture();
            }
            room.pass(1.2);
            assert_eq!(room.look(places), [[90, 80, 0]; 3], "{mix:?}");
            assert_eq!(room.show.scene.len(), 1);
        }
    }

    #[test]
    fn another_effect_goes_on_from_a_change() {
        let mut room = Room::new((1..=9).collect(), 1, choice(Effect::Mix(Mix::Liquid)));
        room.pass(1.5);
        room.show.go(1);
        room.pass(0.3);
        let before = room.picture();
        // The photo is the same, and so it only loses its way of coming.
        room.show.choose(choice(Effect::Cube));
        room.pass(0.02);
        let (change, ..) = room.show.change.unwrap();
        assert!(
            matches!(change, Change::Mix(_, Mix::Plain, _)),
            "{change:?}"
        );
        assert!(apart(&before, &room.picture()) < 2.0);
        room.pass(0.5);
        assert_eq!(room.look([(100, 450), (720, 450)]), [[90, 60, 0]; 2]);
        // And the other way round: the next photo shows what was chosen.
        room.show.go(1);
        room.pass(0.3);
        let before = room.picture();
        room.show.choose(choice(Effect::Mix(Mix::Liquid)));
        room.pass(0.02);
        assert_eq!(room.show.photo(), Some(5));
        assert!(apart(&before, &room.picture()) < 2.0);
        // Nothing else comes while it's paused.
        room.pass(1.5);
        room.show.play(false);
        room.show.choose(choice(Effect::Mix(Mix::Plain)));
        room.pass(0.1);
        assert_eq!((room.show.photo(), room.show.scene.len()), (Some(5), 2));
        // A shader that isn't ready is no reason to wait.
        room.show.choose(choice(Effect::Mix(Mix::Melt)));
        room.show.go(1);
        room.pass(1.0);
        assert_eq!(room.show.photo(), Some(6));
        assert!(!room.developer.is_warm(Mix::Melt));
    }

    #[test]
    fn surprises_all_come_once() {
        let mut room = Room::new((1..=9).collect(), 0, choice(Effect::Surprise));
        room.pass(1.0);
        let mut seen = HashSet::new();
        for _ in Mix::ALL {
            room.show.go(1);
            room.pass(0.02);
            let Some((Change::Mix(_, mix, _), ..)) = room.show.change else {
                panic!("{:?}", room.show.change);
            };
            seen.insert(mix);
        }
        assert_eq!(seen.len(), Mix::ALL.len());
    }

    #[test]
    fn somebody_goes_past_photos_that_have_depth() {
        let deep = Choice {
            deep: true,
            ..choice(Effect::Fade)
        };
        let goes_evenly = |places: &[i32], most: i32| {
            let steps: Vec<i32> = places.windows(2).map(|two| two[1] - two[0]).collect();
            let back = steps.iter().any(|a| steps.iter().any(|b| a * b < 0));
            assert!(
                !back && steps.iter().all(|step| step.abs() <= most),
                "{places:?}"
            );
            places[places.len() - 1] - places[0]
        };
        // On a flat photo, nothing moves. What's in front of the rest goes by.
        let mut flat = Room::new(vec![18, 19], 0, choice(Effect::Fade));
        flat.pass(1.2);
        assert_eq!(goes_evenly(&lights(&mut flat, 15, 0.1), 0), 0);
        let mut room = Room::new(vec![18, 19], 0, deep);
        room.pass(1.2);
        let far = goes_evenly(&lights(&mut room, 15, 0.1), 2).abs();
        assert!((8..20).contains(&far), "{far}");

        // While it's paused, it looks from where the mouse is: further to the right, what's
        // near is further left.
        room.show.play(false);
        room.pass(1.0);
        assert!(!room.show.tick(0.02, &mut room.pictures, screen()));
        for (x, wanted) in [(1.0, -105), (0.0, 210), (0.5, -105)] {
            let before = light(&mut room);
            room.show.look((x, 0.5));
            goes_evenly(&lights(&mut room, 30, 0.1), 90);
            let far = light(&mut room) - before;
            assert!((far - wanted).abs() <= 6, "{x}: {far} from {before}");
        }

        // With an effect of its own, somebody goes around it, and much further.
        let around = Choice {
            effect: Effect::Perspective,
            ..deep
        };
        let mut round = Room::new(vec![18, 19], 0, around);
        round.pass(1.2);
        let places = lights(&mut round, 15, 0.1);
        let wide = goes_evenly(&places, 16).abs();
        assert!(wide > 2 * far, "{wide}, and {far} past it");

        // It comes and goes slowly, also if depths are late.
        room.show.choose(choice(Effect::Fade));
        goes_evenly(&lights(&mut room, 70, 0.02), 2);
        let alike = apart(&room.picture(), &flat.picture());
        assert!(alike < 0.2, "{alike}");
        let mut late = Room::new(vec![18, 19], 0, deep);
        late.blind = true;
        late.pass(1.5);
        let before = light(&mut late);
        assert!((before - light(&mut flat)).abs() <= 1);
        late.blind = false;
        // On the way there, it turns around, as the walk goes the other way.
        let places = lights(&mut late, 65, 0.02);
        let most = places.windows(2).map(|two| (two[1] - two[0]).abs()).max();
        assert!(most <= Some(2), "{places:?}");
        assert!(places.iter().any(|at| at - before > 15), "{places:?}");
    }

    #[test]
    fn photos_keep_their_depth_while_they_change() {
        // All the way from one photo to the next, and some time before and after it, how
        // much is different from one moment to the next?
        let most = |effect: Effect, deep: bool| {
            let choice = Choice {
                deep,
                ..choice(effect)
            };
            let mut room = Room::new(vec![18, 19], 0, choice);
            room.pass(2.0);
            let mut before = room.picture();
            let mut most = 0.0f64;
            for _ in 0..140 {
                room.pass(0.02);
                let now = room.picture();
                most = most.max(apart(&before, &now));
                before = now;
                // In space, they're cards.
                let has = room.show.scene.iter().all(|slide| !slide.deep.is_off());
                assert_eq!(has, deep && effect != Effect::Cube);
            }
            assert_eq!(room.show.photo(), Some(19), "{effect:?}");
            most
        };
        // Going around it is quicker then, but never a jump.
        let round = most(Effect::Perspective, true);
        assert!(round < 8.0, "{round}");
        let effects = [Effect::Fade, Effect::Slide, Effect::Mix(Mix::Plain)];
        for effect in effects.into_iter().chain([Effect::Cube]) {
            let (deep, flat) = (most(effect, true), most(effect, false));
            assert!(deep < flat + 1.0, "{effect:?}: {deep}, and {flat} if flat");
        }
    }

    #[test]
    fn all_of_a_photo_can_be_seen_while_somebody_goes_around_it() {
        let choice = Choice {
            deep: true,
            ..choice(Effect::Perspective)
        };
        let mut room = Room::new(vec![18, 19], 0, choice);
        room.pass(2.0);
        room.show.play(false);
        let (width, height) = (SCREEN.0 as u32, SCREEN.1 as u32);
        // It's brighter than its surroundings, which are the same photo, but blurred.
        let is_photo = |picture: &Pixels, x: u32, y: u32| picture.at(x, y)[1] > 80;
        for (x, y) in (0..9).map(|i| (f64::from(i % 3) / 2.0, f64::from(i / 3) / 2.0)) {
            room.show.look((x, y));
            room.pass(2.0);
            let picture = room.picture();
            let high = |x: u32| (0..height).filter(|y| is_photo(&picture, x, *y)).count();
            let across: Vec<usize> = (0..width).map(high).collect();
            let wide = |y: u32| (0..width).filter(|x| is_photo(&picture, *x, y)).count();
            let edges = [
                across[0],
                across[width as usize - 1],
                wide(0),
                wide(height - 1),
            ];
            assert_eq!(edges, [0; 4], "{x} {y}");
            let part = across.iter().sum::<usize>() as f64 / (SCREEN.0 * SCREEN.1);
            assert!((0.5..0.9).contains(&part), "{x} {y}: {part}");
            // From the right, its right side is nearer, and the other way around.
            let first = across.iter().position(|high| *high > 0).unwrap();
            let last = across.iter().rposition(|high| *high > 0).unwrap();
            let taller = across[last - 40] as f64 - across[first + 40] as f64;
            let way = (x - 0.5) * 2.0;
            assert!(
                y != 0.5 || way == 0.0 || taller * way > 40.0,
                "{x} {y}: {taller}"
            );
        }

        // Somebody goes on, and changes their mind in the middle of it.
        room.show.play(true);
        room.show.go(1);
        for by in [1, -1] {
            let mut before = room.picture();
            let mut most = 0.0f64;
            for _ in 0..25 {
                room.pass(0.02);
                let now = room.picture();
                most = most.max(apart(&before, &now));
                before = now;
            }
            assert!(most < 2.0, "{most}");
            room.show.go(by);
        }
    }

    #[test]
    fn a_tall_photo_has_itself_behind_it() {
        let places = [(20, 450), (1420, 450), (720, 450)];
        let mut room = Room::new(vec![23, 24], 0, choice(Effect::Fade));
        room.pass(2.0);
        let photo = [90, 204, 0];
        assert_eq!(room.look(places), [[0; 3], [0; 3], photo]);
        let mut room = Room::new(vec![23, 24], 0, choice(Effect::Mix(Mix::Melt)));
        // It comes out of the dark with the photo, and nowhere are there both of them.
        room.pass(0.6);
        let [left, right, middle] = room.look(places);
        assert!(
            left[1] > 10 && left[1] < 90 && middle[1] < 190,
            "{left:?} {middle:?}"
        );
        assert!(left[1].abs_diff(right[1]) < 3);
        room.pass(1.4);
        let [left, right, middle] = room.look(places);
        assert_eq!(middle, photo);
        assert!(
            left[1].abs_diff(102) < 4 && right[1].abs_diff(102) < 4,
            "{left:?}"
        );
        // Its edge is where it was before, and it's the same while the next one comes.
        let still = room.picture();
        room.show.go(0);
        room.show.ask(1, 1, true);
        room.pass(0.02);
        assert!(apart(&still, &room.picture()) < 2.0);
        let count = room.show.backdrops.len();
        assert_eq!(count, 2);
        room.pass(1.5);
        room.picture();
        assert_eq!(room.show.backdrops.len(), 1);
    }
}
