//! One picture made of several: where each photo goes on it.
//!
//! A mosaic is a page that's cut in two, and each half again, until there's one
//! photo in each part. However it's cut, there's one shape of page that all photos
//! fit without losing anything, and it follows from their own shapes. So this looks
//! for cuts whose page is almost the one that's wanted, and with photos of about the
//! same size. What's left over is trimmed from every photo, a little from each.
//!
//! Everything here is measured in parts of the page's longer side.

use serde::{Deserialize, Serialize};

/// No page has room for more.
pub const MOST: usize = 100;

/// The longest side of a page as a file, in pixels. That's a poster of 1 m.
pub const LONGEST: u32 = 12_000;

/// It takes so many photos to go all around another.
pub const TO_FRAME: usize = 9;

/// The widest space between photos.
const WIDEST: f64 = 0.05;
/// The roundest corners.
const ROUNDEST: f64 = 0.06;
/// How tall the line with a title is, with the room around it.
const LINE: f64 = 0.105;
/// The part of a page that its largest photo gets, if one is to stand out.
const LARGE: f64 = 0.45;
/// How much photos may be turned on a pile, in radians.
const TURNED: f64 = 0.21;
/// How much larger or smaller than the others one of them can be.
const SIZES: (f64, f64) = (0.3, 3.5);
/// The white around a photo whose sides measure 1.
const FRAME: f64 = 0.045;
/// What there's more of below it, for each part around it.
const FOOT: f64 = 3.4;
/// How far a shadow reaches, compared to a frame.
const SHADOW: f64 = 1.1;
/// How tall captions are on a contact sheet, at least and at most, and how much of
/// the place for a photo that is. Then how much room their line takes.
const LETTERS: (f64, f64, f64) = (0.009, 0.026, 0.085);
const LINES: f64 = 1.7;

/// How photos are laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// All of about the same size, in their own shapes.
    #[default]
    Mosaic,
    /// One large photo, and the others wherever they fit.
    Feature,
    /// One large photo in the middle, and the others all around it.
    Frame,
    /// Even rows, for which photos are cropped.
    Grid,
    /// Like prints on a table.
    Pile,
    /// Small and whole, in rows, to find photos again.
    Sheet,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Mosaic,
        Self::Feature,
        Self::Frame,
        Self::Grid,
        Self::Pile,
        Self::Sheet,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mosaic => "Mosaic",
            Self::Feature => "Feature",
            Self::Frame => "Frame",
            Self::Grid => "Grid",
            Self::Pile => "Pile",
            Self::Sheet => "Contact Sheet",
        }
    }

    /// Whether one photo is to be larger than the others.
    pub fn has_large(self) -> bool {
        matches!(self, Self::Feature | Self::Frame)
    }
}

/// What's around a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Border {
    None,
    White,
    /// White, with room to write on below the photo.
    Polaroid,
}

/// What stands below a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Captions {
    None,
    Date,
    Place,
    /// Of its file.
    Name,
}

/// What a collage is like, except for its photos.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Design {
    pub kind: Kind,
    /// Width for each unit of height.
    pub shape: f64,
    /// Between photos and around them, from 0 to 1.
    pub space: f64,
    /// How round their corners are, from 0 to 1.
    pub round: f64,
    /// Red, green and blue of the page.
    pub paper: [u8; 3],
    /// Stands below the photos, if there is one.
    pub title: String,
    /// These are as it suits the layout until the user wants something else.
    pub border: Option<Border>,
    pub shadow: Option<bool>,
    pub captions: Option<Captions>,
    /// One of the photos covers the page, below the others.
    pub backdrop: bool,
    /// How long the page is as a file, in pixels. Otherwise that depends on how
    /// large the photos are.
    pub pixels: Option<u32>,
}

impl Default for Design {
    fn default() -> Self {
        Self {
            kind: Kind::default(),
            shape: 1.5,
            space: 0.2,
            round: 0.0,
            paper: [255; 3],
            title: String::new(),
            border: None,
            shadow: None,
            captions: None,
            backdrop: false,
            pixels: None,
        }
    }
}

impl Design {
    /// Width and height of the page.
    pub fn page(&self) -> (f64, f64) {
        (self.shape.min(1.0), (1.0 / self.shape).min(1.0))
    }

    /// Between photos.
    fn gap(&self) -> f64 {
        self.space * WIDEST
    }

    /// Where photos go: left, top, width and height.
    fn room(&self) -> [f64; 4] {
        let (width, height) = self.page();
        let around = match self.kind {
            // They may lie across the edge.
            Kind::Pile => 0.0,
            _ => self.gap(),
        };
        let below = if self.has_title() { LINE } else { around };
        [
            around,
            around,
            width - 2.0 * around,
            height - around - below,
        ]
    }

    pub fn has_title(&self) -> bool {
        !self.title.trim().is_empty()
    }

    /// The middle of the title and the most room it has. For the other photos,
    /// it's about as high above the edge as it's below them.
    pub fn title_place(&self) -> [f64; 4] {
        let (width, height) = self.page();
        let up = LINE / 2.0 + self.gap() * 0.25;
        [width / 2.0, height - up, width * 0.9, LINE * 0.56]
    }

    pub fn border(&self) -> Border {
        self.border.unwrap_or(match self.kind {
            Kind::Pile => Border::White,
            _ => Border::None,
        })
    }

    pub fn shadow(&self) -> bool {
        self.shadow.unwrap_or(self.kind == Kind::Pile)
    }

    /// Whether there's room for words below each photo.
    pub fn takes_captions(&self) -> bool {
        self.kind == Kind::Sheet || self.border() == Border::Polaroid
    }

    pub fn captions(&self) -> Captions {
        match self.kind {
            _ if !self.takes_captions() => Captions::None,
            Kind::Sheet => self.captions.unwrap_or(Captions::Name),
            _ => self.captions.unwrap_or(Captions::None),
        }
    }

    /// Whether words on the page have to be dark.
    pub fn is_light(&self) -> bool {
        if self.backdrop {
            // Nobody knows what's below them. They have a shadow then.
            return false;
        }
        let [r, g, b] = self.paper.map(|v| v as f64 / 255.0);
        0.3 * r + 0.59 * g + 0.11 * b > 0.5
    }

    pub(crate) fn radius(&self) -> f64 {
        self.round * ROUNDEST
    }
}

/// Part of a photo: left, top, width and height, each from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Part {
    pub const ALL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };

    /// The most there can be of a photo in another shape, with its subject in view.
    fn of(photo: &Photo, shape: f64) -> Self {
        let subject = photo.subject;
        // Where to start, so that the subject is in the middle. If it doesn't fit,
        // heads matter more than feet.
        let start = |seen: f64, at: f64, size: f64| {
            let middle = at + size / 2.0 - seen / 2.0;
            let start = if size > seen { at } else { middle };
            start.clamp(0.0, 1.0 - seen)
        };
        if shape > photo.shape {
            let height = photo.shape / shape;
            // Without a subject, what's a little above the middle matters most.
            let (y, size) = subject.map_or((0.45, 0.0), |s| (s.y, s.height));
            Self {
                y: start(height, y, size),
                height,
                ..Self::ALL
            }
        } else {
            let width = shape / photo.shape;
            let (x, size) = subject.map_or((0.5, 0.0), |s| (s.x, s.width));
            Self {
                x: start(width, x, size),
                width,
                ..Self::ALL
            }
        }
    }

    fn mix(self, to: Self, part: f64) -> Self {
        Self {
            x: mix(self.x, to.x, part),
            y: mix(self.y, to.y, part),
            width: mix(self.width, to.width, part),
            height: mix(self.height, to.height, part),
        }
    }
}

fn mix(from: f64, to: f64, part: f64) -> f64 {
    from + (to - from) * part
}

/// What has to be known about a photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Photo {
    /// Width for each unit of height.
    pub shape: f64,
    /// What it's of, if that's known.
    pub subject: Option<Part>,
}

/// Where a photo is on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    /// Its middle.
    pub x: f64,
    pub y: f64,
    /// With its frame.
    pub width: f64,
    pub height: f64,
    /// Clockwise, in radians.
    pub turn: f64,
    /// How wide the white around it is, and how much more there is below it.
    pub frame: f64,
    pub foot: f64,
    /// How far its shadow reaches, if it has one.
    pub shadow: f64,
    /// The radius of its corners.
    pub round: f64,
    /// Where its caption is: how far below its middle, how wide it can get, and how
    /// tall it is. All zero if there's none.
    pub words: [f64; 3],
    /// What's seen of the photo.
    pub part: Part,
}

impl Piece {
    /// As much of a photo as fits an area: left, top, width and height.
    pub fn new([x, y, width, height]: [f64; 4], photo: &Photo) -> Self {
        Self {
            x: x + width / 2.0,
            y: y + height / 2.0,
            width,
            height,
            turn: 0.0,
            frame: 0.0,
            foot: 0.0,
            shadow: 0.0,
            round: 0.0,
            words: [0.0; 3],
            part: Part::of(photo, width / height),
        }
    }

    /// A photo below all the others that covers the page.
    pub fn backdrop(photo: &Photo, design: &Design) -> Self {
        let (width, height) = design.page();
        Self::new([0.0, 0.0, width, height], photo)
    }

    /// Something that's so far below its middle, as it's turned.
    fn below(&self, down: f64) -> (f64, f64) {
        let (sin, cos) = self.turn.sin_cos();
        (self.x - down * sin, self.y + down * cos)
    }

    /// The photo without what's around it: its middle, width and height.
    pub fn inside(&self) -> [f64; 4] {
        let (x, y) = self.below(-self.foot / 2.0);
        let width = self.width - 2.0 * self.frame;
        let height = self.height - 2.0 * self.frame - self.foot;
        [x, y, width, height]
    }

    /// The middle of its caption, and the room there is for that.
    pub fn caption(&self) -> Option<[f64; 4]> {
        let [down, width, height] = self.words;
        let (x, y) = self.below(down);
        (height > 0.0).then_some([x, y, width, height])
    }

    /// Which part of the photo is at a place on the page, from 0 to 1 across and
    /// down. None if that's on what's around it.
    pub fn at(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let [middle_x, middle_y, width, height] = self.inside();
        let (sin, cos) = self.turn.sin_cos();
        let (x, y) = (x - middle_x, y - middle_y);
        let across = (cos * x + sin * y) / width + 0.5;
        let down = (cos * y - sin * x) / height + 0.5;
        let is_there = (0.0..=1.0).contains(&across) && (0.0..=1.0).contains(&down);
        let Part {
            x,
            y,
            width,
            height,
        } = self.part;
        is_there.then_some((x + across * width, y + down * height))
    }

    /// Where its corners are, clockwise from the top left one.
    pub fn corners(&self) -> [(f64, f64); 4] {
        let (sin, cos) = self.turn.sin_cos();
        [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(|(x, y)| {
            let (x, y) = (x * self.width, y * self.height);
            (self.x + cos * x - sin * y, self.y + sin * x + cos * y)
        })
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (sin, cos) = self.turn.sin_cos();
        let (x, y) = (x - self.x, y - self.y);
        let (along, down) = (cos * x + sin * y, cos * y - sin * x);
        along.abs() <= self.width / 2.0 && down.abs() <= self.height / 2.0
    }

    /// On the way from one place to another.
    pub fn mix(self, to: Self, part: f64) -> Self {
        Self {
            x: mix(self.x, to.x, part),
            y: mix(self.y, to.y, part),
            width: mix(self.width, to.width, part),
            height: mix(self.height, to.height, part),
            turn: mix(self.turn, to.turn, part),
            frame: mix(self.frame, to.frame, part),
            foot: mix(self.foot, to.foot, part),
            shadow: mix(self.shadow, to.shadow, part),
            round: mix(self.round, to.round, part),
            words: [0, 1, 2].map(|i| mix(self.words[i], to.words[i], part)),
            part: self.part.mix(to.part, part),
        }
    }
}

/// A photo's place on a pile.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Spot {
    /// Its middle, as parts of the room there is.
    x: f64,
    y: f64,
    turn: f64,
    /// Compared to what it would be by itself.
    size: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Plan {
    Cuts(Cuts),
    /// How many photos are in each row.
    Rows(Vec<usize>),
    Pile(Vec<Spot>),
    Sheet,
}

/// A way to lay out photos. It stays the same while the space between them changes,
/// and when two of them trade places.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// Which photo is at each place.
    order: Vec<usize>,
    plan: Plan,
}

impl Layout {
    /// Finds a good one. The same number leads to the same one again, and other
    /// numbers to others. The first photo is the large one, if there's to be one.
    pub fn new(photos: &[Photo], design: &Design, seed: u64) -> Self {
        let mut order: Vec<usize> = (0..photos.len()).collect();
        let mut dice = Dice::new(seed);
        if seed > 0 {
            let first = design.kind.has_large() as usize;
            dice.shuffle(&mut order[first.min(photos.len())..]);
        }
        let shapes: Vec<f64> = photos.iter().map(|photo| photo.shape).collect();
        let plan = match design.kind {
            _ if photos.is_empty() => Plan::Rows(Vec::new()),
            Kind::Mosaic | Kind::Feature => {
                Plan::Cuts(Cuts::find(&shapes, &mut order, design, &mut dice))
            }
            Kind::Frame => Plan::Cuts(Cuts::around(&shapes, &mut order, design, &mut dice)),
            Kind::Sheet => Plan::Sheet,
            Kind::Grid => Plan::Rows(rows(&shapes, &order, design)),
            Kind::Pile => return Self::pile_up(order, photos, design, &mut dice),
        };
        Self { order, plan }
    }

    /// The first of some shapes of page that photos fit about as well as any.
    pub fn best_shape(photos: &[Photo], design: &Design, shapes: &[f64]) -> Option<f64> {
        /// More than this fit any page.
        const FEW: usize = 12;
        if photos.len() > FEW {
            return shapes.first().copied();
        }
        let lost = |shape: &f64| {
            let design = Design {
                shape: *shape,
                ..design.clone()
            };
            let pieces = Self::new(photos, &design, 0).pieces(photos, &design);
            let left = pieces.iter().map(|(_, p)| p.part.width * p.part.height);
            1.0 - left.sum::<f64>() / photos.len().max(1) as f64
        };
        let all: Vec<f64> = shapes.iter().map(lost).collect();
        let least = all.iter().copied().reduce(f64::min)?;
        let good = all.iter().position(|lost| *lost < least + 0.05)?;
        Some(shapes[good])
    }

    /// Of a few piles, the one where every photo is seen best.
    fn pile_up(order: Vec<usize>, photos: &[Photo], design: &Design, dice: &mut Dice) -> Self {
        const TRIES: usize = 4;
        const STEPS: usize = 24;
        let least = |order: &[usize], spots: &[Spot]| {
            let pile = Self {
                order: order.to_vec(),
                plan: Plan::Pile(spots.to_vec()),
            };
            least_seen(&pile.pieces(photos, design), design.page())
        };
        let piles = (0..TRIES).map(|_| {
            let spots = spread(photos.len(), design, dice);
            (least(&order, &spots), spots)
        });
        let best = piles.reduce(|best, next| if next.0.1 > best.0.1 { next } else { best });
        let Some(((mut at, mut seen), mut spots)) = best else {
            unreachable!("there are some")
        };
        let mut order = order;
        for _ in 0..STEPS {
            // What's hidden comes to the top, unless it hides others even more.
            let (mut above, mut raised) = (order.clone(), spots.clone());
            let photo = above.remove(at);
            above.push(photo);
            let spot = raised.remove(at);
            raised.push(spot);
            let next = least(&above, &raised);
            if next.1 <= seen {
                break;
            }
            (at, seen) = next;
            (order, spots) = (above, raised);
        }
        Self {
            order,
            plan: Plan::Pile(spots),
        }
    }

    /// Which photo is at each place.
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    /// Lets two photos trade places.
    pub fn swap(&mut self, one: usize, other: usize) {
        let place = |photo| self.order.iter().position(|p| *p == photo);
        if let (Some(one), Some(other)) = (place(one), place(other)) {
            self.order.swap(one, other);
        }
    }

    /// Takes a photo off a pile. Nothing else changes there. The ones after it move
    /// up in the list of photos.
    pub fn take_off(&mut self, photo: usize) {
        let place = self.order.iter().position(|p| *p == photo);
        if let (Plan::Pile(spots), Some(at)) = (&mut self.plan, place) {
            spots.remove(at);
            self.order.remove(at);
            for other in self.order.iter_mut().filter(|other| **other > photo) {
                *other -= 1;
            }
        }
    }

    /// Puts another photo on top of a pile: the next one of the list.
    pub fn put_on(&mut self, seed: u64) {
        let photo = self.order.len();
        if let Plan::Pile(spots) = &mut self.plan {
            let mut dice = Dice::new(seed ^ (photo as u64) << 32);
            spots.push(Spot {
                x: 0.2 + 0.6 * dice.next(),
                y: 0.2 + 0.6 * dice.next(),
                turn: (dice.next() * 2.0 - 1.0) * TURNED,
                size: 1.0,
            });
            self.order.push(photo);
        }
    }

    /// How large a photo of a pile is compared to the others, and how it's turned.
    pub fn hold(&self, photo: usize) -> Option<(f64, f64)> {
        let at = self.order.iter().position(|p| *p == photo)?;
        match &self.plan {
            Plan::Pile(spots) => Some((spots[at].size, spots[at].turn)),
            _ => None,
        }
    }

    /// Turns and resizes a photo of a pile around its middle.
    pub fn adjust(
        &mut self,
        photo: usize,
        (size, turn): (f64, f64),
        photos: &[Photo],
        design: &Design,
    ) {
        let place = |layout: &Self| {
            let pieces = layout.pieces(photos, design);
            pieces.into_iter().find(|p| p.0 == photo).map(|p| p.1)
        };
        let Some(before) = place(self) else { return };
        let at = self.order.iter().position(|p| *p == photo);
        if let (Plan::Pile(spots), Some(at)) = (&mut self.plan, at) {
            spots[at].size = size.clamp(SIZES.0, SIZES.1);
            spots[at].turn = turn;
            if let Some(after) = place(self) {
                let (x, y) = (before.x, before.y);
                self.move_to(at, &Piece { x, y, ..after }, design);
            }
        }
    }

    /// Puts a photo of a pile on top of the others, or below them.
    pub fn raise(&mut self, photo: usize, up: bool) {
        let place = self.order.iter().position(|p| *p == photo);
        if let (Plan::Pile(spots), Some(at)) = (&mut self.plan, place) {
            let to = if up { spots.len() - 1 } else { 0 };
            let spot = spots.remove(at);
            spots.insert(to, spot);
            self.order.remove(at);
            self.order.insert(to, photo);
        }
    }

    pub fn is_pile(&self) -> bool {
        matches!(self.plan, Plan::Pile(_))
    }

    /// Where every photo is, from the lowest to the topmost.
    pub fn pieces(&self, photos: &[Photo], design: &Design) -> Vec<(usize, Piece)> {
        let room = design.room();
        let areas = match &self.plan {
            Plan::Pile(spots) => return self.pile(spots, photos, design),
            Plan::Sheet => return self.sheet(photos, design),
            Plan::Cuts(cuts) => {
                let shapes: Vec<f64> = self.order.iter().map(|p| photos[*p].shape).collect();
                cuts.areas(&shapes, room, design.gap())
            }
            Plan::Rows(rows) => areas(rows, room, design.gap()),
        };
        // All frames are equally wide, however large the photos are.
        let unit = FRAME * (room[2] * room[3] / self.order.len().max(1) as f64).sqrt();
        let place = |(photo, area): (&usize, [f64; 4])| {
            let known = &photos[*photo];
            let mut piece = Self::frame(Piece::new(area, known), unit, design);
            let [_, _, width, height] = piece.inside();
            piece.part = Part::of(known, width.max(1e-4) / height.max(1e-4));
            (*photo, piece)
        };
        self.order.iter().zip(areas).map(place).collect()
    }

    /// Puts everything around a photo that the design wants there. It doesn't get
    /// any larger from that. `unit` is how wide a white frame is.
    fn frame(piece: Piece, unit: f64, design: &Design) -> Piece {
        // Small ones have room for something else than white.
        let unit = unit.min(0.12 * piece.width.min(piece.height));
        let (frame, foot) = match design.border() {
            Border::None => (0.0, 0.0),
            Border::White => (unit, 0.0),
            Border::Polaroid => (unit, unit * FOOT),
        };
        let words = match design.captions() {
            Captions::None => [0.0; 3],
            _ if foot == 0.0 => [0.0; 3],
            _ => {
                let down = (piece.height - foot - frame) / 2.0;
                [down, piece.width - 2.0 * frame, 0.52 * foot]
            }
        };
        Piece {
            frame,
            foot,
            words,
            shadow: if design.shadow() { SHADOW * unit } else { 0.0 },
            round: design.radius(),
            ..piece
        }
    }

    fn pile(&self, spots: &[Spot], photos: &[Photo], design: &Design) -> Vec<(usize, Piece)> {
        let [left, top, width, height] = design.room();
        // Enough for the table to be covered, but not for only one or two photos.
        let area = (1.6 / spots.len() as f64).min(0.34) * width * height;
        // With more space, they're smaller.
        let side = area.sqrt() * (1.12 - 0.6 * design.space);
        let place = |(photo, spot): (&usize, &Spot)| {
            let shape = photos[*photo].shape;
            let (mut w, mut h) = (side * shape.sqrt(), side / shape.sqrt());
            let fits = (0.8 * width / w).min(0.8 * height / h).min(1.0) * spot.size;
            let unit = FRAME * side * spot.size;
            let (frame, foot) = match design.border() {
                Border::None => (0.0, 0.0),
                Border::White => (unit, 0.0),
                Border::Polaroid => (unit, unit * FOOT),
            };
            (w, h) = (w * fits + 2.0 * frame, h * fits + 2.0 * frame + foot);
            let edge = |length: f64| length / spot.size.max(1.0);
            let piece = Piece {
                x: left + within(spot.x, edge(w), width),
                y: top + within(spot.y, edge(h), height),
                width: w,
                height: h,
                turn: spot.turn,
                ..Piece::new([0.0, 0.0, shape, 1.0], &photos[*photo])
            };
            (*photo, Self::frame(piece, unit, design))
        };
        self.order.iter().zip(spots).map(place).collect()
    }

    /// Whole photos in as many columns as make them the largest, with room for a line
    /// of words below each. The last row starts on the left like the others.
    fn sheet(&self, photos: &[Photo], design: &Design) -> Vec<(usize, Piece)> {
        let [left, top, width, height] = design.room();
        let count = self.order.len();
        // They'd run into each other without any.
        let gap = design.gap().max(0.004);
        let has_words = design.captions() != Captions::None && design.border() != Border::Polaroid;
        let cell = |columns: usize| {
            let rows = count.div_ceil(columns);
            let part = |all: f64, count: usize| (all - gap * (count as f64 - 1.0)) / count as f64;
            let (wide, tall) = (part(width, columns), part(height, rows));
            let letters = match has_words {
                true => (LETTERS.2 * wide.min(tall)).clamp(LETTERS.0, LETTERS.1),
                false => 0.0,
            };
            (wide, tall, letters)
        };
        let place = |columns: usize, at: usize| {
            let (wide, tall, letters) = cell(columns);
            let shape = photos[self.order[at]].shape;
            let free = tall - LINES * letters;
            let unit = FRAME * (wide * free).max(0.0).sqrt();
            let (frame, foot) = match design.border() {
                Border::None => (0.0, 0.0),
                Border::White => (unit, 0.0),
                Border::Polaroid => (unit, unit * FOOT),
            };
            let (w, h) = (wide - 2.0 * frame, free - 2.0 * frame - foot);
            let h = h.min(w / shape).max(1e-4);
            let (w, h) = (h * shape + 2.0 * frame, h + 2.0 * frame + foot);
            let x = left + (at % columns) as f64 * (wide + gap) + wide / 2.0;
            let y = top + (at / columns) as f64 * (tall + gap);
            let middle = y + free / 2.0;
            let mut piece = Piece {
                x,
                y: middle,
                width: w,
                height: h,
                ..Piece::new([0.0, 0.0, shape, 1.0], &photos[self.order[at]])
            };
            piece = Self::frame(piece, unit, design);
            if has_words {
                piece.words = [y + tall - letters * LINES / 2.0 - middle, wide, letters];
            }
            piece
        };
        let area = |columns: usize| -> f64 {
            let places = (0..count).map(|at| place(columns, at).inside());
            places.map(|[_, _, width, height]| width * height).sum()
        };
        let columns = (1..=count).max_by(|a, b| area(*a).total_cmp(&area(*b)));
        let columns = columns.unwrap_or(1);
        let place = |at: usize| (self.order[at], place(columns, at));
        (0..count).map(place).collect()
    }

    /// Moves the middle of a photo on a pile, which then lies on top. The opposite of
    /// what [`pieces`](Self::pieces) does.
    pub fn drag(&mut self, photo: usize, piece: &Piece, design: &Design) {
        self.raise(photo, true);
        if self.is_pile() {
            self.move_to(self.order.len() - 1, piece, design);
        }
    }

    fn move_to(&mut self, at: usize, piece: &Piece, design: &Design) {
        let [left, top, width, height] = design.room();
        let part = |at: f64, size: f64, all: f64| {
            let (low, high) = (within(0.0, size, all), within(1.0, size, all));
            // The largest ones can't go anywhere.
            match high - low {
                room if room > 1e-6 => ((at - low) / room).clamp(0.0, 1.0),
                _ => 0.5,
            }
        };
        if let Plan::Pile(spots) = &mut self.plan {
            let edge = |length: f64| length / spots[at].size.max(1.0);
            let (wide, tall) = (edge(piece.width), edge(piece.height));
            spots[at].x = part(piece.x - left, wide, width);
            spots[at].y = part(piece.y - top, tall, height);
        }
    }
}

/// Where the middle of a photo is on a pile, given how far across that is. Not much
/// of a photo is beyond the edge, unless it was made larger than the others.
fn within(at: f64, size: f64, all: f64) -> f64 {
    let inset = (0.44 * size).min(all / 2.0);
    mix(inset, all - inset, at)
}

/// How many photos go in each row, so that they lose the least.
fn rows(shapes: &[f64], order: &[usize], design: &Design) -> Vec<usize> {
    let count = shapes.len();
    let share = |rows: usize| -> Vec<usize> {
        // Longer ones come last.
        let (each, more) = (count / rows, count % rows);
        let longer = rows - more;
        (0..rows).map(|r| each + (r >= longer) as usize).collect()
    };
    let loss = |rows: &Vec<usize>| {
        let areas = areas(rows, design.room(), design.gap());
        let lost = |(photo, area): (&usize, [f64; 4])| {
            (area[2] / area[3] / shapes[*photo]).ln().abs() / count as f64
        };
        let uneven = rows.first() != rows.last();
        order.iter().zip(areas).map(lost).sum::<f64>() + if uneven { 0.12 } else { 0.0 }
    };
    let all = (1..=count).map(share);
    all.min_by(|a, b| loss(a).total_cmp(&loss(b)))
        .unwrap_or_default()
}

fn areas(rows: &[usize], [x, y, width, height]: [f64; 4], gap: f64) -> Vec<[f64; 4]> {
    let part = |all: f64, count: usize| (all - gap * (count as f64 - 1.0)) / count as f64;
    let tall = part(height, rows.len());
    let row = |(at, count): (usize, &usize)| {
        let top = y + at as f64 * (tall + gap);
        let wide = part(width, *count);
        (0..*count).map(move |i| [x + i as f64 * (wide + gap), top, wide, tall])
    };
    rows.iter().enumerate().flat_map(row).collect()
}

/// Lays photos out on a table so that something is seen of each.
fn spread(count: usize, design: &Design, dice: &mut Dice) -> Vec<Spot> {
    let [_, _, width, height] = design.room();
    // A place for each, and as few empty ones as possible.
    let rows = ((count as f64 * height / width).sqrt().round() as usize).clamp(1, count);
    let cells = areas(
        &(0..rows)
            .map(|r| count * (r + 1) / rows - count * r / rows)
            .collect::<Vec<_>>(),
        [0.0, 0.0, 1.0, 1.0],
        0.0,
    );
    let mut spots: Vec<Spot> = cells
        .into_iter()
        .map(|[x, y, w, h]| {
            let mut off = || dice.next() * 0.4 - 0.2;
            let (across, down) = (off(), off());
            Spot {
                x: x + w * (0.5 + across),
                y: y + h * (0.5 + down),
                turn: (dice.next() * 2.0 - 1.0) * TURNED,
                size: 1.0,
            }
        })
        .collect();
    // The page is as full at its edges as in the middle.
    let stretch = |spots: &mut Vec<Spot>, of: fn(&mut Spot) -> &mut f64| {
        let all: Vec<f64> = spots.iter_mut().map(|s| *of(s)).collect();
        let low = all.iter().copied().fold(1.0, f64::min);
        let high = all.iter().copied().fold(0.0, f64::max);
        for spot in spots {
            let at = of(spot);
            *at = if high - low > 0.2 {
                (*at - low) / (high - low)
            } else {
                0.5 + (*at - 0.5) * 0.5
            };
        }
    };
    stretch(&mut spots, |s| &mut s.x);
    stretch(&mut spots, |s| &mut s.y);
    dice.shuffle(&mut spots);
    spots
}

/// The place of the photo that's hidden the most, and how much of it is seen,
/// compared to its size.
fn least_seen(pieces: &[(usize, Piece)], (width, height): (f64, f64)) -> (usize, f64) {
    const STEP: f64 = 1.0 / 48.0;
    let mut seen = vec![0u32; pieces.len()];
    let steps = |length: f64| (0..(length / STEP) as usize).map(|at| (at as f64 + 0.5) * STEP);
    for y in steps(height) {
        for x in steps(width) {
            if let Some(top) = pieces.iter().rposition(|(_, piece)| piece.contains(x, y)) {
                seen[top] += 1;
            }
        }
    }
    let part = |(at, (seen, (_, piece))): (usize, (u32, &(usize, Piece)))| {
        (at, seen as f64 * STEP * STEP / (piece.width * piece.height))
    };
    let parts = seen.into_iter().zip(pieces).enumerate().map(part);
    parts.min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((0, 1.0))
}

/// A page cut into parts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Cuts {
    /// Parts come before what they're parts of, so the whole page is last.
    nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Node {
    /// One place for a photo.
    Leaf(usize),
    /// Two parts next to each other, or one above the other.
    Cut { beside: bool, parts: [usize; 2] },
}

/// Width as it follows from height: so many times that, and so much more. That's
/// because of the space between photos.
type Width = (f64, f64);

impl Cuts {
    /// Starts with any, and changes it step by step. At first it may also get a
    /// little worse, or it would end up at the first that has no better neighbor.
    fn find(shapes: &[f64], order: &mut Vec<usize>, design: &Design, dice: &mut Dice) -> Self {
        /// How often to start over.
        const RUNS: usize = 3;
        /// How much worse it may get at first.
        const WARM: f64 = 0.4;
        let count = shapes.len();
        let room = design.room();
        let gap = design.gap();
        let weight = weight(count, design);
        let steps = steps(count) / RUNS;
        let mut work = Work::default();
        let mut measure = |cuts: &Self, order: &[usize]| {
            cuts.loss(order, shapes, weight, (room[2], room[3], gap), &mut work)
        };
        let mut best = (f64::MAX, Self { nodes: Vec::new() }, order.clone());
        for _ in 0..RUNS {
            let mut own = order.clone();
            let mut cuts = Self::random(&own, weight, room[2] / room[3], dice);
            let mut loss = measure(&cuts, &own);
            if loss < best.0 {
                best = (loss, cuts.clone(), own.clone());
            }
            for step in 0..steps {
                let warm = WARM * (1.0 - step as f64 / steps as f64).powi(3);
                let nodes = [dice.below(cuts.nodes.len()), dice.below(cuts.nodes.len())];
                let photos = [dice.below(count), dice.below(count)];
                let sides = [dice.below(2), dice.below(2)];
                let what = dice.below(3);
                // Doing the same again undoes it.
                let change = |cuts: &mut Self, own: &mut Vec<usize>| match what {
                    0 => {
                        own.swap(photos[0], photos[1]);
                        photos[0] != photos[1]
                    }
                    1 => cuts.graft(nodes, sides),
                    _ => cuts.turn(nodes[0]),
                };
                if !change(&mut cuts, &mut own) {
                    continue;
                }
                let next = measure(&cuts, &own);
                if next < loss + warm * dice.next().powi(3) {
                    loss = next;
                    if loss < best.0 {
                        best = (loss, cuts.clone(), own.clone());
                    }
                } else {
                    change(&mut cuts, &mut own);
                }
            }
        }
        *order = best.2;
        best.1
    }

    /// The first photo in the middle, and a strip of others on each side of it. If
    /// there are many, more strips go around those. Looks for how many go where, and
    /// for which.
    fn around(shapes: &[f64], order: &mut Vec<usize>, design: &Design, dice: &mut Dice) -> Self {
        const WARM: f64 = 0.3;
        /// So many go around before the strips get too thin.
        const RING: usize = 22;
        let others = shapes.len() - 1;
        if shapes.len() < TO_FRAME {
            // A side with only one photo is larger than the one in the middle.
            return Self::find(shapes, order, design, dice);
        }
        // Each ring is longer than the one inside of it.
        let count = others.div_ceil(RING).min(3);
        let long = |ring: usize| 1.0 + 0.45 * ring as f64;
        let all: f64 = (0..count).map(long).sum();
        let mut left = others;
        let rings: Vec<Vec<Ring>> = (0..count)
            .map(|ring| {
                let share = (others as f64 * long(ring) / all).round() as usize;
                let share = if ring + 1 == count { left } else { share };
                left -= share;
                Ring::all(share)
            })
            .collect();

        let room = design.room();
        let weight = weight(shapes.len(), design);
        let mut work = Work::default();
        let mut measure = |cuts: &Self, order: &[usize]| {
            let room = (room[2], room[3], design.gap());
            cuts.loss(order, shapes, weight, room, &mut work)
        };
        let mut chosen: Vec<Ring> = rings.iter().map(|all| all[all.len() / 2]).collect();
        let mut cuts = Self::rings(&chosen);
        let mut loss = measure(&cuts, order);
        let mut best = (loss, cuts.clone(), order.clone());
        let steps = steps(shapes.len());
        for step in 0..steps {
            let warm = WARM * (1.0 - step as f64 / steps as f64).powi(3);
            let limit = |loss: f64, dice: &mut Dice| loss + warm * dice.next().powi(3);
            if dice.below(8) == 0 {
                let ring = dice.below(count);
                let other = rings[ring][dice.below(rings[ring].len())];
                let before = std::mem::replace(&mut chosen[ring], other);
                let changed = Self::rings(&chosen);
                let next = measure(&changed, order);
                if next < limit(loss, dice) {
                    (loss, cuts) = (next, changed);
                } else {
                    chosen[ring] = before;
                }
            } else {
                let (one, other) = (1 + dice.below(others), 1 + dice.below(others));
                order.swap(one, other);
                let next = measure(&cuts, order);
                if next < limit(loss, dice) {
                    loss = next;
                } else {
                    order.swap(one, other);
                }
            }
            if loss < best.0 {
                best = (loss, cuts.clone(), order.clone());
            }
        }
        *order = best.2;
        best.1
    }

    /// Cuts strips off the page until only the first photo is left in the middle.
    fn rings(rings: &[Ring]) -> Self {
        let mut nodes = vec![Node::Leaf(0)];
        let (mut next, mut whole) = (1, 0);
        for ring in rings {
            let [above, below, left, right] = ring.strips;
            let rows = [(above, true, true), (below, true, false)];
            let columns = [(left, false, true), (right, false, false)];
            let strips = match ring.sides_along {
                true => [rows, columns],
                false => [columns, rows],
            };
            for (count, beside, is_first) in strips.into_iter().flatten() {
                let mut strip = None;
                for _ in 0..count {
                    nodes.push(Node::Leaf(next));
                    next += 1;
                    let leaf = nodes.len() - 1;
                    strip = Some(match strip {
                        None => leaf,
                        Some(before) => {
                            let parts = [before, leaf];
                            nodes.push(Node::Cut { beside, parts });
                            nodes.len() - 1
                        }
                    });
                }
                if let Some(strip) = strip {
                    let parts = match is_first {
                        true => [strip, whole],
                        false => [whole, strip],
                    };
                    // A row of photos is cut off from side to side.
                    let beside = !beside;
                    nodes.push(Node::Cut { beside, parts });
                    whole = nodes.len() - 1;
                }
            }
        }
        Self { nodes }
    }

    /// Cuts the page wherever it seems right, with photos in their order.
    fn random(
        order: &[usize],
        weight: impl Fn(usize) -> f64 + Copy,
        shape: f64,
        dice: &mut Dice,
    ) -> Self {
        fn cut(
            nodes: &mut Vec<Node>,
            (first, order): (usize, &[usize]),
            weight: &dyn Fn(usize) -> f64,
            shape: f64,
            dice: &mut Dice,
        ) -> usize {
            if order.len() == 1 {
                nodes.push(Node::Leaf(first));
                return nodes.len() - 1;
            }
            let at = match order.len() {
                2 => 1,
                // The large photo is one half, or part of one with few others.
                n if weight(order[0]) > 1.5 => 1 + dice.below(n.div_ceil(4)),
                n => {
                    let about = n as f64 * (0.3 + 0.4 * dice.next());
                    (about.round() as usize).clamp(1, n - 1)
                }
            };
            let (one, other) = order.split_at(at);
            let size = |photos: &[usize]| photos.iter().map(|p| weight(*p)).sum::<f64>();
            let part = size(one) / (size(one) + size(other));
            // A wide area is rather cut from top to bottom.
            let beside = dice.next() < shape * shape / (1.0 + shape * shape);
            let (left, right) = match beside {
                true => (shape * part, shape * (1.0 - part)),
                false => (shape / part, shape / (1.0 - part)),
            };
            let mut parts = [
                cut(nodes, (first, one), weight, left, dice),
                cut(nodes, (first + at, other), weight, right, dice),
            ];
            if dice.next() < 0.3 {
                parts.reverse();
            }
            nodes.push(Node::Cut { beside, parts });
            nodes.len() - 1
        }
        let mut nodes = Vec::with_capacity(2 * order.len());
        cut(&mut nodes, (0, order), &weight, shape, dice);
        Self { nodes }
    }

    /// Cuts a part the other way. Returns whether it's cut at all.
    fn turn(&mut self, node: usize) -> bool {
        match &mut self.nodes[node] {
            Node::Leaf(_) => false,
            Node::Cut { beside, .. } => {
                *beside = !*beside;
                true
            }
        }
    }

    /// Lets one side of a cut trade places with one side of another. Returns whether
    /// that's possible.
    fn graft(&mut self, [one, other]: [usize; 2], sides: [usize; 2]) -> bool {
        let part = |node: usize, side: usize| match self.nodes[node] {
            Node::Cut { parts, .. } => Some(parts[side]),
            Node::Leaf(_) => None,
        };
        let (Some(first), Some(second)) = (part(one, sides[0]), part(other, sides[1])) else {
            return false;
        };
        // Parts still have to come before the whole. So nothing becomes a part of
        // itself, either.
        if one == other || first >= other || second >= one {
            return false;
        }
        for (node, side, part) in [(one, sides[0], second), (other, sides[1], first)] {
            if let Node::Cut { parts, .. } = &mut self.nodes[node] {
                parts[side] = part;
            }
        }
        true
    }

    /// The width that each part would like to have.
    fn widths(&self, shape: impl Fn(usize) -> f64, gap: f64, widths: &mut Vec<Width>) {
        widths.clear();
        for node in &self.nodes {
            widths.push(match *node {
                Node::Leaf(place) => (shape(place), 0.0),
                Node::Cut { beside, parts } => {
                    let [(a, b), (c, d)] = parts.map(|part| widths[part]);
                    if beside {
                        (a + c, b + d + gap)
                    } else {
                        // Both heights and the gap add up.
                        let times = 1.0 / (1.0 / a + 1.0 / c);
                        (times, times * (b / a + d / c - gap))
                    }
                }
            });
        }
    }

    /// Goes from the whole page to its parts.
    fn divide(
        &self,
        widths: &[Width],
        room: [f64; 4],
        gap: f64,
        areas: &mut Vec<[f64; 4]>,
        mut leaf: impl FnMut(usize, [f64; 4]),
    ) {
        areas.clear();
        areas.resize(self.nodes.len(), room);
        for (at, node) in self.nodes.iter().enumerate().rev() {
            let [x, y, width, height] = areas[at];
            match *node {
                Node::Leaf(place) => leaf(place, areas[at]),
                Node::Cut { beside, parts } => {
                    let (all, wanted) = if beside {
                        (width, parts.map(|p| widths[p].0 * height + widths[p].1))
                    } else {
                        (height, parts.map(|p| (width - widths[p].1) / widths[p].0))
                    };
                    let wanted = wanted.map(|size| size.max(1e-4));
                    let left = (all - gap).max(1e-4);
                    let first = left * wanted[0] / (wanted[0] + wanted[1]);
                    let second = left - first;
                    let after = first + gap;
                    [areas[parts[0]], areas[parts[1]]] = match beside {
                        true => [[x, y, first, height], [x + after, y, second, height]],
                        false => [[x, y, width, first], [x, y + after, width, second]],
                    };
                }
            }
        }
    }

    /// How far this is from what's wanted.
    fn loss(
        &self,
        order: &[usize],
        shapes: &[f64],
        weight: impl Fn(usize) -> f64,
        (width, height, gap): (f64, f64, f64),
        work: &mut Work,
    ) -> f64 {
        let Work { widths, areas } = work;
        self.widths(|place| shapes[order[place]], gap, widths);
        let whole = widths[widths.len() - 1];
        let wanted = whole.0 * height + whole.1;
        // This much is trimmed from every photo, on one side or the other.
        let trimmed = (wanted.max(1e-3) / width).ln().abs();
        let all: f64 = order.iter().map(|photo| weight(*photo)).sum();
        let share = width * height / all;
        let (mut uneven, mut worst) = (0.0, 0.0f64);
        let (mut large, mut largest) = (None, 0.0f64);
        self.divide(widths, [0.0, 0.0, width, height], gap, areas, |place, a| {
            let size = a[2] * a[3];
            let weight = weight(order[place]);
            let off = (size / (share * weight)).ln();
            uneven += off * off;
            worst = worst.max(off * off);
            match weight > 1.0 {
                true => large = Some(size),
                false => largest = largest.max(size),
            }
        });
        // One that's to stand out has to, or that's all lost.
        let lost = large.map_or(0.0, |large| (2.0 * largest / large).ln().max(0.0));
        // Nobody misses a few hundredths.
        let trimmed = trimmed + 8.0 * (trimmed - 0.04).max(0.0);
        trimmed + uneven / order.len() as f64 + 0.6 * worst + 6.0 * lost
    }

    /// The area of each place.
    fn areas(&self, shapes: &[f64], room: [f64; 4], gap: f64) -> Vec<[f64; 4]> {
        let mut widths = Vec::new();
        self.widths(|place| shapes[place], gap, &mut widths);
        let mut all = vec![[0.0; 4]; shapes.len()];
        self.divide(&widths, room, gap, &mut Vec::new(), |place, area| {
            all[place] = area
        });
        all
    }
}

/// How large the place for each photo should be, compared to the others.
fn weight(count: usize, design: &Design) -> impl Fn(usize) -> f64 + Copy + use<> {
    let large = match design.kind.has_large() && count > 1 {
        true => LARGE / (1.0 - LARGE) * (count as f64 - 1.0),
        false => 1.0,
    };
    move |photo| if photo == 0 { large.max(1.0) } else { 1.0 }
}

/// How many ways to try. It takes about as long for any number of photos.
fn steps(count: usize) -> usize {
    match count {
        1 => 0,
        _ => (4_000_000 / count).min(150_000).min(400 << count.min(12)),
    }
}

/// Strips of photos around something.
#[derive(Clone, Copy, Debug)]
struct Ring {
    /// How many are above it, below it, on its left and on its right.
    strips: [usize; 4],
    /// Those at the sides go all the way along the others, or the other way around.
    sides_along: bool,
}

impl Ring {
    /// Every way to put so many photos around something, about as many on one side as
    /// on the other. There's at least one on each.
    fn all(count: usize) -> Vec<Self> {
        let mut all = Vec::new();
        for above in 1..count {
            for (below, right) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                let left = count.checked_sub(2 * above + below + right);
                let Some(left) = left.filter(|left| left % 2 == 0 && *left > 0) else {
                    continue;
                };
                let strips = [above, above + below, left / 2, left / 2 + right];
                for sides_along in [false, true] {
                    all.push(Self {
                        strips,
                        sides_along,
                    });
                }
            }
        }
        all
    }
}

/// Memory to use again.
#[derive(Default)]
struct Work {
    widths: Vec<Width>,
    areas: Vec<[f64; 4]>,
}

/// Numbers that look random, but are the same every time (xorshift64*).
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        let mut dice = Self(seed ^ 0x9e37_79b9_7f4a_7c15);
        // Zero is where it would stay forever.
        dice.0 = dice.0.max(1);
        dice
    }

    /// From 0 up to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let number = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d);
        (number >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, count: usize) -> usize {
        ((self.next() * count as f64) as usize).min(count - 1)
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for at in (1..list.len()).rev() {
            list.swap(at, self.below(at + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: [f64; 7] = [1.5, 1.333, 0.667, 1.5, 0.75, 1.0, 1.778];

    fn photos(count: usize) -> Vec<Photo> {
        let shapes = SHAPES.iter().cycle().take(count);
        shapes
            .map(|&shape| Photo {
                shape,
                subject: None,
            })
            .collect()
    }

    fn all(pieces: &[(usize, Piece)]) -> Vec<usize> {
        let mut all: Vec<usize> = pieces.iter().map(|piece| piece.0).collect();
        all.sort();
        all
    }

    /// How much is left of a photo.
    fn left(piece: &Piece) -> f64 {
        piece.part.width * piece.part.height
    }

    #[test]
    fn photos_fill_the_page_side_by_side() {
        for kind in [Kind::Mosaic, Kind::Feature, Kind::Frame, Kind::Grid] {
            for shape in [1.5, 1.0, std::f64::consts::FRAC_1_SQRT_2, 16.0 / 9.0] {
                for count in [1, 2, 3, 5, 8, 13, 40, MOST] {
                    for (space, title) in [(0.0, ""), (0.4, ""), (0.4, "Lofoten")] {
                        let design = Design {
                            kind,
                            shape,
                            space,
                            title: title.into(),
                            ..Design::default()
                        };
                        let photos = photos(count);
                        let layout = Layout::new(&photos, &design, 3);
                        let pieces = layout.pieces(&photos, &design);
                        let what = format!("{count} photos, {design:?}");
                        assert_eq!(all(&pieces), (0..count).collect::<Vec<_>>(), "{what}");
                        let [x, y, width, height] = design.room();
                        let mut covered = 0.0;
                        for (i, (_, a)) in pieces.iter().enumerate() {
                            let (left, top) = (a.x - a.width / 2.0, a.y - a.height / 2.0);
                            assert!(a.width > 0.004 && a.height > 0.004, "{what} {a:?}");
                            assert!(left > x - 1e-9 && top > y - 1e-9, "{what} {a:?}");
                            assert!(left + a.width < x + width + 1e-9, "{what} {a:?}");
                            assert!(top + a.height < y + height + 1e-9, "{what} {a:?}");
                            covered += a.width * a.height;
                            for (_, b) in &pieces[i + 1..] {
                                let across = (a.x - b.x).abs() - (a.width + b.width) / 2.0;
                                let down = (a.y - b.y).abs() - (a.height + b.height) / 2.0;
                                let apart = across.max(down);
                                assert!(apart > design.gap() - 1e-9, "{what} {a:?} {b:?}");
                            }
                        }
                        if space == 0.0 {
                            assert!((covered - width * height).abs() < 1e-6, "{what}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn little_is_trimmed_and_sizes_are_alike() {
        for count in [2, 3, 4, 6, 9, 16, 30, 60] {
            for shape in [1.5, 1.0, 0.8] {
                let photos = photos(count);
                let design = Design {
                    shape,
                    ..Design::default()
                };
                for seed in 0..4 {
                    let pieces = Layout::new(&photos, &design, seed).pieces(&photos, &design);
                    let what = format!("{count} photos on {shape}, {seed}");
                    let least = pieces.iter().map(|p| left(&p.1)).fold(1.0, f64::min);
                    // With two or three photos, there aren't many ways.
                    let enough = [0.5, 0.6, 0.8][(count > 2) as usize + (count > 4) as usize];
                    assert!(least > enough, "{what}: {least}");
                    let sizes = pieces.iter().map(|p| p.1.width * p.1.height);
                    let (small, large) = sizes.fold((1.0f64, 0.0f64), |(low, high), size| {
                        (low.min(size), high.max(size))
                    });
                    assert!(large / small < 7.0, "{what}: {small} {large}");
                }
            }
        }
    }

    #[test]
    fn the_page_suits_the_photos() {
        let shapes = [1.5, 4.0 / 3.0, 1.0, 0.75, 2.0 / 3.0];
        let photo = |shape| Photo {
            shape,
            subject: None,
        };
        let best = |photos: &[Photo]| Layout::best_shape(photos, &Design::default(), &shapes);
        // Two wide ones go below each other, and two tall ones side by side.
        assert_eq!(best(&[photo(1.5); 2]), Some(0.75));
        assert_eq!(best(&[photo(0.6667); 2]), Some(4.0 / 3.0));
        assert_eq!(best(&[photo(1.0)]), Some(1.0));
        // Many fit any page.
        assert_eq!(best(&photos(20)), Some(1.5));
        assert_eq!(best(&[]), Some(1.5));
    }

    #[test]
    fn the_first_photo_stands_out() {
        for count in [3, 5, 9, 25] {
            let photos = photos(count);
            let design = Design {
                kind: Kind::Feature,
                ..Design::default()
            };
            for seed in 0..5 {
                let pieces = Layout::new(&photos, &design, seed).pieces(&photos, &design);
                let size = |piece: &Piece| piece.width * piece.height;
                let first = pieces.iter().find(|p| p.0 == 0).unwrap();
                let first = size(&first.1);
                let others = pieces.iter().filter(|p| p.0 != 0);
                let largest = others.map(|p| size(&p.1)).fold(0.0, f64::max);
                assert!(first > 1.5 * largest, "{count} {seed}: {first} {largest}");
            }
        }
    }

    #[test]
    fn a_frame_goes_around_its_photo() {
        for count in [TO_FRAME, 10, 14, 30, MOST] {
            for shape in [1.5, 0.75] {
                let photos = photos(count);
                let design = Design {
                    kind: Kind::Frame,
                    shape,
                    ..Design::default()
                };
                let (width, height) = design.page();
                for seed in 0..3 {
                    let pieces = Layout::new(&photos, &design, seed).pieces(&photos, &design);
                    let what = format!("{count} on {shape}, {seed}");
                    let size = |piece: &Piece| piece.width * piece.height;
                    let first = pieces.iter().find(|p| p.0 == 0).unwrap().1;
                    let others: Vec<Piece> =
                        pieces.iter().filter(|p| p.0 != 0).map(|p| p.1).collect();
                    let largest = others.iter().map(size).fold(0.0, f64::max);
                    assert!(size(&first) > 1.2 * largest, "{what}");
                    let off = (first.x / width - 0.5)
                        .abs()
                        .max((first.y / height - 0.5).abs());
                    assert!(off < 0.17, "{what}: {off}");
                    // There's something on every side of it.
                    let (right, down) = (first.width / 2.0, first.height / 2.0);
                    for (x, y) in [(right, 0.0), (-right, 0.0), (0.0, down), (0.0, -down)] {
                        let (x, y) = (first.x + 1.08 * x, first.y + 1.08 * y);
                        // There may be space between two of them just there.
                        let near = |piece: &Piece| {
                            let beside = |by: f64| piece.contains(x + by, y + by);
                            [-0.02, 0.0, 0.02].into_iter().any(beside)
                        };
                        assert!(others.iter().any(near), "{what}: nothing at {x}, {y}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_contact_sheet_has_whole_photos_in_rows_with_words_below() {
        for count in [1, 2, 7, 24, MOST] {
            for border in [None, Some(Border::White), Some(Border::Polaroid)] {
                let photos = photos(count);
                let design = Design {
                    kind: Kind::Sheet,
                    border,
                    ..Design::default()
                };
                let pieces = Layout::new(&photos, &design, 0).pieces(&photos, &design);
                let (width, height) = design.page();
                assert!(pieces.iter().enumerate().all(|(i, piece)| i == piece.0));
                for (at, (photo, piece)) in pieces.iter().enumerate() {
                    let what = format!("{at} of {count} with {border:?}: {piece:?}");
                    assert_eq!(piece.part, Part::ALL, "{what}");
                    let [_, _, wide, tall] = piece.inside();
                    assert!((wide / tall - photos[*photo].shape).abs() < 1e-6, "{what}");
                    let [x, y, room, letters] = piece.caption().unwrap();
                    assert!(letters > 0.004 && room > 0.0, "{what}");
                    assert!(x > 0.0 && x < width && y + letters / 2.0 < height, "{what}");
                    if border != Some(Border::Polaroid) {
                        let below = y - letters / 2.0 - piece.y - piece.height / 2.0;
                        assert!(below > -1e-9, "{what}");
                    }
                    for (_, other) in &pieces[at + 1..] {
                        assert!(!other.contains(x, y), "{what} is below {other:?}");
                        let apart = (piece.x - other.x).abs() - (piece.width + other.width) / 2.0;
                        let below = (piece.y - other.y).abs() - (piece.height + other.height) / 2.0;
                        assert!(apart.max(below) > 0.003, "{what} {other:?}");
                    }
                }
                // Photos below each other start on the left.
                assert!(pieces.iter().all(|piece| piece.1.x > pieces[0].1.x - 0.08));
            }
        }
    }

    #[test]
    fn borders_take_nothing_from_the_space_between_photos() {
        let photos = photos(6);
        for kind in Kind::ALL {
            let of = |border: Border, shadow: bool| {
                let design = Design {
                    kind,
                    border: Some(border),
                    shadow: Some(shadow),
                    round: 0.5,
                    captions: Some(Captions::Date),
                    ..Design::default()
                };
                let layout = Layout::new(&photos, &design, 1);
                layout.pieces(&photos, &design)
            };
            let sizes = [Border::None, Border::White, Border::Polaroid].map(|border| {
                let pieces = of(border, border == Border::White);
                for (photo, piece) in &pieces {
                    let what = format!("{kind:?} {border:?} {piece:?}");
                    assert_eq!(piece.frame > 0.0, border != Border::None, "{what}");
                    assert_eq!(piece.foot > 0.0, border == Border::Polaroid, "{what}");
                    assert_eq!(piece.shadow > 0.0, border == Border::White, "{what}");
                    let has_words = kind == Kind::Sheet || border == Border::Polaroid;
                    assert_eq!(piece.caption().is_some(), has_words, "{what}");
                    // Nothing is squeezed.
                    let [_, _, width, height] = piece.inside();
                    let seen = photos[*photo].shape * piece.part.width / piece.part.height;
                    assert!((width / height / seen - 1.0).abs() < 1e-6, "{what}");
                }
                pieces.iter().map(|p| p.1.width).sum::<f64>()
            });
            if !matches!(kind, Kind::Pile | Kind::Sheet) {
                assert!((sizes[0] - sizes[2]).abs() < 1e-9, "{kind:?}: {sizes:?}");
            }
        }
    }

    #[test]
    fn a_design_and_a_layout_can_be_kept() {
        let photos = photos(9);
        for kind in Kind::ALL {
            let design = Design {
                kind,
                title: "Oslo, \"again\"".into(),
                border: Some(Border::Polaroid),
                pixels: Some(1920),
                ..Design::default()
            };
            let layout = Layout::new(&photos, &design, 4);
            let text = serde_json::to_string(&(&design, &layout)).unwrap();
            let (one, other): (Design, Layout) = serde_json::from_str(&text).unwrap();
            let same = |a: &Piece, b: &Piece| (a.x - b.x).abs() + (a.width - b.width).abs() < 1e-9;
            assert_eq!(one, design);
            let (a, b) = (other.pieces(&photos, &one), layout.pieces(&photos, &design));
            assert!(
                a.iter()
                    .zip(&b)
                    .all(|(a, b)| a.0 == b.0 && same(&a.1, &b.1))
            );
        }
        // One from another version has what's new.
        let old: Design = serde_json::from_str(r#"{"shape": 0.75}"#).unwrap();
        assert_eq!((old.shape, old.kind), (0.75, Kind::Mosaic));
    }

    #[test]
    fn a_photo_is_found_below_the_mouse_however_it_is_turned() {
        let photo = Photo {
            shape: 2.0,
            subject: None,
        };
        let piece = Piece {
            turn: std::f64::consts::FRAC_PI_2,
            frame: 0.01,
            foot: 0.04,
            part: Part::ALL,
            ..Piece::new([0.3, 0.2, 0.42, 0.26], &photo)
        };
        // What was above it is now on its right, and the foot on its left.
        let [x, y, width, height] = piece.inside();
        assert!((x - 0.53).abs() < 1e-9 && (y - 0.33).abs() < 1e-9);
        assert!((width - 0.4).abs() < 1e-9 && (height - 0.2).abs() < 1e-9);
        let near = |at: Option<(f64, f64)>, wanted: (f64, f64)| {
            let (x, y) = at.unwrap();
            assert!(
                (x - wanted.0).abs() < 1e-6 && (y - wanted.1).abs() < 1e-6,
                "{x} {y}"
            );
        };
        near(piece.at(x, y), (0.5, 0.5));
        near(piece.at(x + 0.09, y - 0.19), (0.025, 0.05));
        assert_eq!(piece.at(x - 0.12, y), None);
        assert!(piece.contains(x - 0.12, y));
        let (left, top) = piece.corners()[0];
        assert!(
            (left - 0.64).abs() < 1e-9 && (top - 0.12).abs() < 1e-9,
            "{left} {top}"
        );
    }

    #[test]
    fn a_layout_stays_until_another_is_asked_for() {
        let photos = photos(9);
        let mut design = Design::default();
        let layout = Layout::new(&photos, &design, 5);
        assert_eq!(layout, Layout::new(&photos, &design, 5));
        assert_ne!(layout, Layout::new(&photos, &design, 6));
        // More space moves nothing far.
        let before = layout.pieces(&photos, &design);
        design.space = 0.5;
        for ((_, a), (_, b)) in before.iter().zip(layout.pieces(&photos, &design)) {
            assert!((a.x - b.x).abs() < 0.06 && (a.y - b.y).abs() < 0.06);
        }
        // Two photos of the same shape trade places, and nothing else changes.
        let mut other = layout.clone();
        other.swap(0, 3);
        let place = |layout: &Layout, photo: usize| {
            let pieces = layout.pieces(&photos, &design);
            pieces.into_iter().find(|p| p.0 == photo).unwrap().1
        };
        assert_eq!(place(&layout, 0), place(&other, 3));
        assert_eq!(place(&layout, 3), place(&other, 0));
        assert_eq!(place(&layout, 4), place(&other, 4));
    }

    #[test]
    fn a_grid_has_no_orphans() {
        let photos = photos(11);
        let design = Design {
            kind: Kind::Grid,
            ..Design::default()
        };
        let pieces = Layout::new(&photos, &design, 0).pieces(&photos, &design);
        let widths: Vec<f64> = pieces.iter().map(|p| p.1.width).collect();
        let (least, most) = (widths[10], widths[0]);
        assert!(most / least < 1.6 && most >= least, "{widths:?}");
        // They're in their order until they're shuffled.
        assert!(pieces.iter().enumerate().all(|(i, piece)| i == piece.0));
    }

    #[test]
    fn everything_on_a_pile_is_seen_and_can_be_moved() {
        for count in [2, 5, 12, 40] {
            let photos = photos(count);
            let design = Design {
                kind: Kind::Pile,
                ..Design::default()
            };
            let mut layout = Layout::new(&photos, &design, 2);
            let pieces = layout.pieces(&photos, &design);
            let (width, height) = design.page();
            let mut seen = vec![0u32; count];
            let mut bare = 0;
            for y in 0..60 {
                for x in 0..90 {
                    let at = ((x as f64 + 0.5) / 90.0, (y as f64 + 0.5) / 60.0);
                    let mut top = pieces.iter().rev();
                    match top.find(|p| p.1.contains(at.0 * width, at.1 * height)) {
                        Some((photo, _)) => seen[*photo] += 1,
                        None => bare += 1,
                    }
                }
            }
            let share = 5400 / count as u32;
            let least = seen.iter().min().unwrap();
            assert!(*least > share / 6, "{count}: {seen:?}");
            assert!(count < 5 || bare < 5400 / 4, "{count}: {bare} are bare");

            // One is taken elsewhere, and is on top there.
            let mut piece = pieces[0].1;
            (piece.x, piece.y) = (0.6 * width, 0.4 * height);
            let photo = pieces[0].0;
            layout.drag(photo, &piece, &design);
            let after = layout.pieces(&photos, &design);
            let (top, moved) = after.last().unwrap();
            assert!(*top == photo && all(&after) == all(&pieces));
            assert!((moved.x - piece.x).abs() < 1e-9 && (moved.y - piece.y).abs() < 1e-9);

            // It's turned and made larger where it is, and put below all of them.
            let moved = *moved;
            layout.adjust(photo, (1.5, 1.2), &photos, &design);
            assert_eq!(layout.hold(photo), Some((1.5, 1.2)));
            let (_, turned) = *layout.pieces(&photos, &design).last().unwrap();
            assert!((turned.x - moved.x).abs() < 1e-9 && (turned.y - moved.y).abs() < 1e-9);
            assert!((turned.width / moved.width - 1.5).abs() < 1e-9 && turned.turn == 1.2);
            assert!((turned.frame / moved.frame - 1.5).abs() < 1e-9);
            layout.adjust(photo, (99.0, 0.0), &photos, &design);
            assert_eq!(layout.hold(photo), Some((SIZES.1, 0.0)));
            layout.raise(photo, false);
            assert_eq!(layout.pieces(&photos, &design)[0].0, photo);

            // Others stay where they are when one goes or another comes.
            let place = |layout: &Layout, photos: &[Photo], photo: usize| {
                let pieces = layout.pieces(photos, &design);
                pieces.into_iter().find(|p| p.0 == photo).unwrap().1
            };
            let mut more = photos.clone();
            more.push(photos[0]);
            let last = place(&layout, &photos, count - 1);
            layout.put_on(7);
            let now = place(&layout, &more, count - 1);
            assert!((now.x - last.x).abs() < 0.12 && now.turn == last.turn);
            assert_eq!(layout.order().last(), Some(&count));
            layout.take_off(0);
            assert_eq!(place(&layout, &more[1..], count - 2).turn, last.turn);
            assert_eq!(all(&layout.pieces(&more[1..], &design)).len(), count);
        }
    }

    #[test]
    fn the_subject_stays_in_view() {
        let part = |x, y, width, height| Part {
            x,
            y,
            width,
            height,
        };
        let photo = |shape, subject| Photo { shape, subject };
        let seen = |photo: Photo, shape: f64| Part::of(&photo, shape);
        // A face on the right of a wide photo, in a square.
        let face = seen(photo(1.5, Some(part(0.8, 0.3, 0.1, 0.2))), 1.0);
        assert!(face.x + face.width > 0.95 && face.height == 1.0, "{face:?}");
        // Somebody taller than there's room for keeps their head.
        let tall = seen(photo(0.667, Some(part(0.3, 0.05, 0.4, 0.9))), 1.5);
        assert!((tall.y - 0.05).abs() < 1e-9, "{tall:?}");
        // The shape is right, whatever it is.
        for (own, wanted) in [(1.5, 0.7), (0.7, 1.5), (1.0, 1.0)] {
            let seen = seen(photo(own, None), wanted);
            assert!((own * seen.width / seen.height - wanted).abs() < 1e-9);
            assert!(seen.x >= 0.0 && seen.x + seen.width <= 1.0 + 1e-9);
            assert!(seen.y >= 0.0 && seen.y + seen.height <= 1.0 + 1e-9);
        }
    }

    #[test]
    fn finding_one_takes_only_a_moment() {
        for (kind, count) in Kind::ALL
            .into_iter()
            .flat_map(|k| [(k, 2), (k, 12), (k, MOST)])
        {
            let photos = photos(count);
            let design = Design {
                kind,
                ..Design::default()
            };
            let started = std::time::Instant::now();
            Layout::new(&photos, &design, 1);
            let took = started.elapsed().as_secs_f64() * 1e3;
            println!("{kind:?} of {count} photos: {took:.1} ms");
            // Many times less when it's optimized and nothing else runs.
            assert!(took < 1500.0, "{count} photos took {took} ms");
        }
    }
}
