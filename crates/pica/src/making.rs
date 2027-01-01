//! A collage in the making: what it is, and how its photos get from where they are
//! to where they go. What can be done to it is in [`crate::collage`].
//!
//! Photos start at their places in the grid and return there. Whatever changes in
//! between, they move on from where they are at that moment.

use crate::{
    motion::Glide,
    pictures::{Detail, Pictures, Want},
};
use pica_edit::{
    Developer, Edit,
    collage::{Captions, Design, Kind, Layout, Part, Photo, Piece},
    paper::{Paper, View, Words},
};
use pica_grid::{
    Area,
    text::{caption, letters},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, f64::consts::TAU};

/// What the page lies on. That's the color of the window.
const TABLE: [u8; 3] = [26; 3];
/// Around the page, in points.
const MARGIN: f64 = 40.0;
/// Photos wait this long for their pictures before they leave the grid, in seconds.
const PATIENCE: f64 = 0.3;
/// Longer than this in pixels, a thumbnail isn't enough.
const SMALL: f64 = 620.0;
/// How many can be better than that at once.
const LARGE: usize = 8;
/// The longest side of a photo that's held above others, in parts of the page, and
/// how far it's dragged until it's that small.
const HELD: f64 = 0.22;
const NEAR: f64 = 0.1;
/// How close to its corner a photo is turned by that, in points.
const REACH: f64 = 13.0;
/// So many captions are drawn in a frame, which takes 1 ms. Until it's their turn, the
/// others are what they were, in another size.
const WRITTEN: usize = 24;
/// Turned less than this, in radians, it's upright.
const UPRIGHT: f64 = 0.03;

/// Everything that can be undone.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// In the order in which they're laid out, where that can be seen.
    pub photos: Vec<u32>,
    /// The one that's large, if one is to be.
    large: Option<u32>,
    /// The one that covers the page below the others, if there's one.
    backdrop: Option<u32>,
    pub design: Design,
    pub seed: u64,
    /// Photos have been moved, so where they are matters more than their order.
    /// A pile stays as it is then.
    by_hand: bool,
    layout: Layout,
    /// The photos as the layout knows them.
    laid: Vec<u32>,
}

/// What's known about photos before they're laid out.
pub type Known = HashMap<u32, Photo>;

/// What can stand below a photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    pub date: String,
    pub place: String,
    pub name: String,
}

impl Said {
    pub fn text(&self, captions: Captions) -> &str {
        match captions {
            Captions::None => "",
            Captions::Date => &self.date,
            Captions::Place => &self.place,
            Captions::Name => &self.name,
        }
    }
}

impl State {
    /// Lays the photos out anew. Takes up to 40 ms, so not where frames are drawn.
    pub fn arranged(mut self, known: &Known) -> Self {
        if self.by_hand && self.layout.is_pile() && self.design.kind == Kind::Pile {
            self.match_pile();
            return self;
        }
        self.by_hand = false;
        self.laid = self.lying();
        let large = self.laid.iter().position(|p| Some(*p) == self.large);
        if let Some(large) = large.filter(|_| self.design.kind.has_large()) {
            self.laid[..=large].rotate_right(1);
        }
        let photos = facts(&self.laid, known);
        self.layout = Layout::new(&photos, &self.design, self.seed);
        self
    }

    /// All but the one below them.
    fn lying(&self) -> Vec<u32> {
        let photos = self.photos.iter().copied();
        photos.filter(|p| Some(*p) != self.backdrop).collect()
    }

    /// Takes off a pile what isn't part of it any more, and puts on what's new.
    fn match_pile(&mut self) {
        let lying = self.lying();
        for at in (0..self.laid.len()).rev() {
            if !lying.contains(&self.laid[at]) {
                self.layout.take_off(at);
                self.laid.remove(at);
            }
        }
        for photo in lying {
            if !self.laid.contains(&photo) {
                self.layout.put_on(self.seed);
                self.laid.push(photo);
            }
        }
    }

    /// Covers the page with one of the photos, or with its color again.
    pub fn cover(&mut self, photo: Option<u32>) {
        self.backdrop = photo.filter(|_| self.photos.len() > 1);
        self.design.backdrop = self.backdrop.is_some();
    }

    pub fn is_large(&self, photo: u32) -> bool {
        self.large == Some(photo)
    }

    pub fn make_large(&mut self, photo: u32) {
        self.large = Some(photo);
        if !self.design.kind.has_large() {
            self.design.kind = Kind::Feature;
        }
    }

    /// Another layout of the same kind, whatever was moved.
    pub fn shuffle(&mut self) {
        self.seed += 1;
        self.by_hand = false;
    }

    /// If photos were moved, their order becomes that on the page, so that something
    /// of it is left in another layout.
    pub fn keep_places(&mut self, known: &Known) {
        if self.layout.is_pile() || !std::mem::take(&mut self.by_hand) {
            return;
        }
        let pieces = self.pieces(known);
        self.photos = pieces.iter().map(|piece| piece.0).collect();
        if self.design.kind.has_large() {
            let size = |piece: &Piece| piece.width * piece.height;
            let largest = pieces
                .iter()
                .filter(|piece| Some(piece.0) != self.backdrop)
                .max_by(|a, b| size(&a.1).total_cmp(&size(&b.1)));
            self.large = largest.map(|piece| piece.0);
        }
    }

    pub fn take_out(&mut self, photo: u32) {
        self.choose(
            self.photos
                .iter()
                .copied()
                .filter(|p| *p != photo)
                .collect(),
        );
    }

    /// Makes it one of these photos. Those that stay keep their order.
    pub fn choose(&mut self, photos: Vec<u32>) {
        self.photos.retain(|photo| photos.contains(photo));
        let new = photos.iter().filter(|photo| !self.photos.contains(photo));
        let new: Vec<u32> = new.copied().collect();
        self.photos.extend(new);
        if self.large.is_none_or(|large| !self.photos.contains(&large)) {
            self.large = self.photos.first().copied();
        }
        let backdrop = self.backdrop.filter(|photo| self.photos.contains(photo));
        self.cover(backdrop);
    }

    /// Where they are on the page.
    pub fn pieces(&self, known: &Known) -> Vec<(u32, Piece)> {
        let pieces = self.layout.pieces(&facts(&self.laid, known), &self.design);
        let named = |(at, piece): (usize, Piece)| (self.laid[at], piece);
        let below = self.backdrop.map(|photo| {
            let known = facts(&[photo], known)[0];
            (photo, Piece::backdrop(&known, &self.design))
        });
        below
            .into_iter()
            .chain(pieces.into_iter().map(named))
            .collect()
    }
}

fn facts(photos: &[u32], known: &Known) -> Vec<Photo> {
    let unknown = Photo {
        shape: 1.5,
        subject: None,
    };
    let of = |photo: &u32| known.get(photo).copied().unwrap_or(unknown);
    photos.iter().map(of).collect()
}

struct Dragged {
    photo: u32,
    /// Where the mouse was pressed, and where it is, in pixels.
    from: (f64, f64),
    to: (f64, f64),
}

impl Dragged {
    /// Moves a photo along. One that's to land on another gets smaller, or it would
    /// hide that.
    fn take(&self, piece: Piece, scale: f64, lies: bool) -> Piece {
        let far = (self.to.0 - self.from.0).hypot(self.to.1 - self.from.1) / scale;
        let small = (HELD * scale / piece.width.max(piece.height)).min(1.0);
        let size = match lies {
            true => 1.0,
            false => 1.0 + (small - 1.0) * (far / NEAR).min(1.0),
        };
        Piece {
            x: self.to.0 + (piece.x - self.from.0) * size,
            y: self.to.1 + (piece.y - self.from.1) * size,
            ..scaled(piece, size)
        }
    }
}

/// A photo that's turned by its corner.
struct Turned {
    photo: u32,
    /// Which of its corners.
    corner: usize,
    /// Where that and its middle were, in pixels.
    from: (f64, f64),
    middle: (f64, f64),
    /// How large it was, and how it was turned.
    held: (f64, f64),
}

/// The edge of a photo that something can be done to.
pub struct Outline {
    /// In pixels, clockwise.
    pub corners: [(f64, f64); 4],
    pub is_chosen: bool,
    /// Where to turn it, if it can be.
    pub knob: Option<(f64, f64)>,
}

/// A caption as it was drawn last: what it says, and the room there was for it.
type Drawn = ((String, u32, u32), Option<Words>);

/// A collage that was put aside to look for more photos, with all that can be undone.
pub struct Past {
    pub state: State,
    undo: Vec<State>,
    redo: Vec<State>,
    kept: Kept,
}

/// What the catalog has of it.
#[derive(Clone, Default)]
pub struct Kept {
    /// What it's known as there, if it is.
    pub draft: Option<i64>,
    /// How it was when it was kept last. One that's new is worth nothing until it's
    /// changed, so that's how it was laid out first.
    pub state: Option<State>,
    /// Whether there's a small picture of that.
    pub is_drawn: bool,
}

impl Past {
    /// One that was kept some other time.
    pub fn kept(draft: i64, state: State, is_drawn: bool) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            kept: Kept {
                draft: Some(draft),
                state: Some(state.clone()),
                is_drawn,
            },
            state,
        }
    }
}

pub struct Making {
    pub state: State,
    pub known: Known,
    edits: HashMap<u32, Edit>,
    /// Where the photos go, from the lowest to the topmost.
    pieces: Vec<(u32, Piece)>,
    /// Where they were when that changed, on screen, and the shape of the page.
    from: HashMap<u32, Piece>,
    was: f64,
    moves: Glide,
    /// How much of it is there. Otherwise there's the grid.
    pub opened: Glide,
    waited: f64,
    view: View,
    /// Around the page, in pixels.
    margin: f64,
    paper: Paper,
    written: Option<(String, u32)>,
    said: HashMap<u32, Said>,
    drawn: HashMap<u32, Drawn>,
    dragged: Option<Dragged>,
    turned: Option<Turned>,
    /// The photo below the mouse.
    pub over: Option<u32>,
    /// The one that was clicked.
    chosen: Option<u32>,
    undo: Vec<State>,
    redo: Vec<State>,
    pub kept: Kept,
}

/// From page to screen.
fn onto_screen(piece: Piece, view: &View) -> Piece {
    Piece {
        x: view.x + piece.x * view.scale,
        y: view.y + piece.y * view.scale,
        ..scaled(piece, view.scale)
    }
}

/// Everything but where it is.
fn scaled(piece: Piece, by: f64) -> Piece {
    Piece {
        width: piece.width * by,
        height: piece.height * by,
        frame: piece.frame * by,
        foot: piece.foot * by,
        shadow: piece.shadow * by,
        round: piece.round * by,
        words: piece.words.map(|v| v * by),
        ..piece
    }
}

/// And back.
fn onto_page(piece: Piece, view: &View) -> Piece {
    Piece {
        x: (piece.x - view.x) / view.scale,
        y: (piece.y - view.y) / view.scale,
        ..scaled(piece, 1.0 / view.scale)
    }
}

impl Making {
    /// `large` is the best photo, and `edits` are for every one that isn't as it was
    /// taken.
    pub fn new(
        (photos, large): (Vec<u32>, Option<u32>),
        design: Design,
        known: Known,
        edits: HashMap<u32, Edit>,
        developer: &Developer,
    ) -> Self {
        let layout = Layout::new(&[], &design, 0);
        let mut moves = Glide::new(0.24);
        moves.go(true);
        moves.tick(1.0);
        Self {
            was: design.shape,
            state: State {
                photos,
                large,
                backdrop: None,
                design,
                seed: 0,
                by_hand: false,
                layout,
                laid: Vec::new(),
            },
            known,
            edits,
            pieces: Vec::new(),
            from: HashMap::new(),
            moves,
            opened: Glide::new(0.26),
            waited: 0.0,
            view: View {
                x: 0.0,
                y: 0.0,
                scale: 1.0,
                target: (1, 1),
                there: 0.0,
                on: Some(TABLE),
            },
            margin: MARGIN,
            paper: Paper::new(developer),
            written: None,
            said: HashMap::new(),
            drawn: HashMap::new(),
            dragged: None,
            turned: None,
            over: None,
            chosen: None,
            kept: Kept::default(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// One that goes on where another was put aside.
    pub fn resume(
        past: Past,
        known: Known,
        edits: HashMap<u32, Edit>,
        developer: &Developer,
    ) -> Self {
        let Past {
            state,
            undo,
            redo,
            kept,
        } = past;
        let photos = (state.photos.clone(), state.large);
        Self {
            was: state.design.shape,
            undo,
            redo,
            kept,
            state,
            ..Self::new(photos, Design::default(), known, edits, developer)
        }
    }

    pub fn past(&self) -> Past {
        Past {
            state: self.state.clone(),
            undo: self.undo.clone(),
            redo: self.redo.clone(),
            kept: self.kept.clone(),
        }
    }

    pub fn is_gone(&self) -> bool {
        self.opened.is_off() && self.is_leaving()
    }

    /// Whether it's on its way back to the grid.
    pub fn is_leaving(&self) -> bool {
        self.waited == f64::MAX
    }

    /// Whether there has been something to see.
    pub fn is_laid_out(&self) -> bool {
        !self.pieces.is_empty()
    }

    pub fn close(&mut self) {
        (self.dragged, self.turned, self.chosen) = (None, None, None);
        self.waited = f64::MAX;
        self.opened.go(false);
    }

    /// Shows something else, once it's laid out. Photos move there.
    pub fn show(&mut self, state: State) {
        self.leave();
        self.state = state;
        self.pieces = self.state.pieces(&self.known);
    }

    /// Photos move from where they are to where they'll be told to go.
    fn leave(&mut self) {
        let now = self.on_screen();
        self.was = self.shape();
        self.from = now.into_iter().collect();
        self.moves = Glide::new(0.24);
        self.moves.go(true);
    }

    /// Changes something that shows at once, like while dragging a slider.
    pub fn change(&mut self, change: impl FnOnce(&mut State)) {
        change(&mut self.state);
        self.pieces = self.state.pieces(&self.known);
    }

    /// Takes note of how it is now, to come back to.
    pub fn note(&mut self) {
        if self.undo.last() != Some(&self.state) {
            self.undo.push(self.state.clone());
        }
        self.redo.clear();
    }

    /// Goes back to before the last change, or does that again.
    pub fn step(&mut self, back: bool) {
        let (from, to) = match back {
            true => (&mut self.undo, &mut self.redo),
            false => (&mut self.redo, &mut self.undo),
        };
        while let Some(state) = from.pop() {
            if state != self.state {
                to.push(self.state.clone());
                return self.show(state);
            }
        }
    }

    /// Learns what photos are of. They may be cropped in another place then.
    pub fn know(&mut self, subjects: Vec<(u32, Part)>) {
        self.leave();
        for (photo, subject) in subjects {
            if let Some(known) = self.known.get_mut(&photo) {
                known.subject = Some(subject);
            }
        }
        self.pieces = self.state.pieces(&self.known);
    }

    /// Learns what to write below photos.
    pub fn hear(&mut self, said: HashMap<u32, Said>) {
        self.said = said;
    }

    /// What stands below a photo now.
    pub fn text(&self, photo: u32) -> &str {
        let said = self.said.get(&photo);
        said.map_or("", |said| said.text(self.state.design.captions()))
    }

    fn shape(&self) -> f64 {
        let part = self.moves.value() as f64;
        self.was + (self.state.design.shape - self.was) * part
    }

    /// Where every photo is at this moment, from the lowest to the topmost.
    fn on_screen(&self) -> Vec<(u32, Piece)> {
        let part = self.moves.value() as f64;
        let mut all: Vec<(u32, Piece)> = self
            .pieces
            .iter()
            .map(|&(photo, piece)| {
                let to = onto_screen(piece, &self.view);
                let from = self.from.get(&photo).copied();
                (photo, from.map_or(to, |from| from.mix(to, part)))
            })
            .collect();
        if let Some(dragged) = &self.dragged
            && let Some(at) = all.iter().position(|piece| piece.0 == dragged.photo)
        {
            let (photo, piece) = all.remove(at);
            let lies = self.state.layout.is_pile();
            all.push((photo, dragged.take(piece, self.view.scale, lies)));
        }
        all
    }

    /// The photo at a place in the window, in pixels.
    pub fn hit(&self, (x, y): (f64, f64)) -> Option<u32> {
        let held = self.dragged.as_ref().map(|dragged| dragged.photo);
        let all = self.on_screen();
        let backdrop = self.state.backdrop;
        let mut all = all.iter().rev();
        all.find(|piece| {
            Some(piece.0) != held && Some(piece.0) != backdrop && piece.1.contains(x, y)
        })
        .map(|piece| piece.0)
    }

    /// Which part of which photo is at a place in the window. That may be the one
    /// below all others.
    pub fn look(&self, (x, y): (f64, f64)) -> Option<(u32, (f64, f64))> {
        let all = self.on_screen();
        let (photo, piece) = all.iter().rev().find(|piece| piece.1.contains(x, y))?;
        Some((*photo, piece.at(x, y)?))
    }

    /// The photo that was clicked, as long as it's there.
    pub fn chosen(&self) -> Option<u32> {
        self.chosen.filter(|photo| self.state.laid.contains(photo))
    }

    /// Chooses a photo, or none. Returns whether one was chosen before.
    pub fn choose(&mut self, photo: Option<u32>) -> bool {
        let before = self.chosen();
        self.chosen = photo;
        before.is_some()
    }

    /// What keys do something to: the one that was clicked, or else the one below the
    /// mouse.
    pub fn target(&self) -> Option<u32> {
        self.chosen().or(self.over)
    }

    /// Where to turn the photo that was clicked: the first of its corners that can be
    /// reached, starting with the one on the top right.
    fn knob(&self) -> Option<(usize, (f64, f64))> {
        let chosen = self.chosen().filter(|_| self.state.layout.is_pile())?;
        let all = self.on_screen();
        let corners = all.iter().find(|piece| piece.0 == chosen)?.1.corners();
        if let Some(turned) = &self.turned {
            return Some((turned.corner, corners[turned.corner]));
        }
        let (width, height) = self.state.design.page();
        let (width, height) = (width * self.view.scale, height * self.view.scale);
        // As far as there's room around the page.
        let margin = 0.7 * self.margin;
        let is_near = |(x, y): (f64, f64)| {
            let (x, y) = (x - self.view.x, y - self.view.y);
            (-margin..width + margin).contains(&x) && (-margin..height + margin).contains(&y)
        };
        let order = [1, 0, 2, 3].map(|at| (at, corners[at]));
        order.into_iter().find(|corner| is_near(corner.1))
    }

    /// Takes hold of that corner, if it's at this place.
    pub fn grab(&mut self, at: (f64, f64)) -> bool {
        let Some((corner, from)) = self.knob() else {
            return false;
        };
        let reach = REACH * self.margin / MARGIN;
        if (at.0 - from.0).hypot(at.1 - from.1) > reach {
            return false;
        }
        let photo = self.chosen;
        let place = self.state.laid.iter().position(|p| Some(*p) == photo);
        let held = place.and_then(|place| self.state.layout.hold(place));
        let all = self.on_screen();
        let piece = all.iter().find(|piece| Some(piece.0) == photo);
        let (Some(photo), Some(held), Some((_, piece))) = (photo, held, piece) else {
            return false;
        };
        self.turned = Some(Turned {
            photo,
            corner,
            from: at,
            middle: (piece.x, piece.y),
            held,
        });
        self.note();
        true
    }

    /// Moves the corner that's held. The photo turns and changes its size around its
    /// middle.
    pub fn pull(&mut self, (x, y): (f64, f64)) {
        let Some(turned) = &self.turned else { return };
        let (photo, (size, turn)) = (turned.photo, turned.held);
        let (middle_x, middle_y) = turned.middle;
        let to = (x - middle_x, y - middle_y);
        let from = (turned.from.0 - middle_x, turned.from.1 - middle_y);
        let size = size * to.0.hypot(to.1) / from.0.hypot(from.1).max(1.0);
        let turn = turn + to.1.atan2(to.0) - from.1.atan2(from.0);
        self.adjust(photo, |_| (size, turn));
    }

    pub fn is_turning(&self) -> bool {
        self.turned.is_some()
    }

    pub fn let_go(&mut self) {
        self.turned = None;
    }

    /// Turns and resizes a photo of a pile, from how it is.
    fn adjust(&mut self, photo: u32, change: impl FnOnce((f64, f64)) -> (f64, f64)) {
        let place = self.state.laid.iter().position(|p| *p == photo);
        let held = place.and_then(|place| self.state.layout.hold(place));
        let (Some(place), Some(held)) = (place, held) else {
            return;
        };
        let (size, turn) = change(held);
        // The short way around.
        let turn = turn - (turn / TAU).round() * TAU;
        let turn = if turn.abs() < UPRIGHT { 0.0 } else { turn };
        let photos = facts(&self.state.laid, &self.known);
        let State { layout, design, .. } = &mut self.state;
        layout.adjust(place, (size, turn), &photos, design);
        self.state.by_hand = true;
        self.pieces = self.state.pieces(&self.known);
    }

    /// The same in steps: so much larger, and so far around. Returns false if photos
    /// lie as they have to.
    pub fn nudge(&mut self, photo: u32, larger: f64, around: f64) -> bool {
        let is_pile = self.state.layout.is_pile();
        if is_pile {
            self.note();
            self.leave();
            self.adjust(photo, |(size, turn)| (size * larger, turn + around));
        }
        is_pile
    }

    /// Puts a photo of a pile on top of the others, or below them.
    pub fn raise(&mut self, photo: u32, up: bool) -> bool {
        let is_pile = self.state.layout.is_pile();
        let place = self.state.laid.iter().position(|p| *p == photo);
        if let Some(place) = place.filter(|_| is_pile) {
            self.note();
            self.state.layout.raise(place, up);
            self.state.by_hand = true;
            self.pieces = self.state.pieces(&self.known);
        }
        is_pile
    }

    /// The edges of the photo below the mouse, and of the one that was clicked.
    pub fn outlines(&self) -> Vec<Outline> {
        let is_pile = self.state.layout.is_pile();
        if self.is_dragging() && is_pile {
            return Vec::new();
        }
        let all = self.on_screen();
        let chosen = self.chosen().filter(|_| !self.is_dragging());
        let over = self
            .over
            .filter(|over| chosen != Some(*over) && !self.is_turning());
        let outline = |photo: Option<u32>, is_chosen: bool| {
            let (_, piece) = all.iter().find(|piece| Some(piece.0) == photo)?;
            Some(Outline {
                corners: piece.corners(),
                is_chosen,
                knob: self.knob().filter(|_| is_chosen).map(|knob| knob.1),
            })
        };
        let all = [outline(over, self.is_dragging()), outline(chosen, true)];
        all.into_iter().flatten().collect()
    }

    pub fn is_dragging(&self) -> bool {
        self.dragged.is_some()
    }

    /// Moves the photo that was pressed on, which may land on another.
    pub fn drag(&mut self, photo: u32, from: (f64, f64), to: (f64, f64)) {
        self.dragged = Some(Dragged { photo, from, to });
        self.over = self.hit(to).filter(|_| !self.state.layout.is_pile());
    }

    /// Lets go of it. It trades places with the one below, or stays there on a pile.
    pub fn drop(&mut self) {
        let Some(photo) = self.dragged.as_ref().map(|dragged| dragged.photo) else {
            return;
        };
        self.note();
        let now = self.on_screen();
        self.leave();
        self.dragged = None;
        let place = |photo: u32| self.state.laid.iter().position(|p| *p == photo);
        let own = place(photo);
        if self.state.layout.is_pile() {
            let piece = now.iter().find(|piece| piece.0 == photo);
            if let (Some(at), Some((_, piece))) = (own, piece) {
                let piece = onto_page(*piece, &self.view);
                self.state.layout.drag(at, &piece, &self.state.design);
                self.state.by_hand = true;
            }
        } else if let (Some(own), Some(other)) = (own, self.over.and_then(place)) {
            self.state.layout.swap(own, other);
            self.state.by_hand = true;
        }
        self.over = None;
        self.pieces = self.state.pieces(&self.known);
    }

    /// Lets it go back to where it was.
    pub fn cancel_drag(&mut self) -> bool {
        if self.turned.take().is_some() {
            // It was noted when it was grabbed.
            if let Some(before) = self.undo.last().cloned() {
                self.show(before);
            }
            return true;
        }
        let was = self.dragged.is_some();
        if was {
            self.leave();
            (self.dragged, self.over) = (None, None);
        }
        was
    }

    /// Moves everything on before a frame. Returns whether there's more to come.
    /// `cell` is where a photo is in the grid.
    pub fn tick(
        &mut self,
        seconds: f64,
        pictures: &mut Pictures,
        (room, scale, target): (Area, f64, (u32, u32)),
        cell: impl Fn(u32) -> Option<Area>,
    ) -> bool {
        let before = self.view;
        self.look_at(room, scale, target);
        if self.pieces.is_empty() && !self.is_gone() {
            // It's being laid out.
            return self.opened.tick(seconds);
        }
        let mut busy = false;
        if self.waited < PATIENCE {
            let mut missing = self.pieces.iter().filter(|(photo, _)| {
                pictures.get(*photo).is_none() && pictures.failure(*photo).is_none()
            });
            self.waited += seconds;
            if missing.next().is_none() || self.waited >= PATIENCE {
                self.waited = PATIENCE;
                self.opened.go(true);
            }
            busy = true;
        }
        busy |= self.opened.tick(seconds);
        let opened = self.opened.value() as f64;
        if opened < 1.0 {
            // From there, or back.
            let known = &self.known;
            let place = |photo: u32| {
                let area = cell(photo)?;
                let piece = Piece::new(
                    [area.x, area.y, area.width, area.height],
                    &Photo {
                        subject: None,
                        ..*known.get(&photo)?
                    },
                );
                Some((photo, piece))
            };
            self.from = self.pieces.iter().filter_map(|p| place(p.0)).collect();
            self.was = self.state.design.shape;
            self.moves = self.opened;
        } else if self.moves.tick(seconds) {
            busy = true;
        } else if before != self.view || !self.from.is_empty() {
            self.from.clear();
            self.was = self.state.design.shape;
        }
        // The page changes its shape on the way.
        self.look_at(room, scale, target);
        busy
    }

    /// Finds the place for the page.
    fn look_at(&mut self, room: Area, scale: f64, target: (u32, u32)) {
        let design = Design {
            shape: self.shape(),
            ..self.state.design.clone()
        };
        let (width, height) = design.page();
        self.margin = MARGIN * scale;
        let margin = self.margin;
        let fits = |room: f64, page: f64| ((room - 2.0 * margin) / page).max(16.0);
        let side = fits(room.width, width)
            .min(fits(room.height, height))
            .floor();
        self.view = View {
            x: (room.x + (room.width - width * side) / 2.0).round(),
            y: (room.y + (room.height - height * side) / 2.0).round(),
            scale: side,
            target,
            there: self.opened.value() as f64,
            on: Some(TABLE),
        };
    }

    /// Pictures to have, most wanted first.
    pub fn wants(&self) -> Vec<Want> {
        let mut wants: Vec<Want> = match self.pieces.is_empty() {
            true => self
                .state
                .photos
                .iter()
                .map(|p| (*p, Detail::Thumb))
                .collect(),
            false => self.pieces.iter().map(|p| (p.0, Detail::Thumb)).collect(),
        };
        let size = |piece: &Piece| {
            let (width, height) = (
                piece.width / piece.part.width,
                piece.height / piece.part.height,
            );
            width.max(height) * self.view.scale
        };
        let mut large: Vec<(f64, u32)> = self.pieces.iter().map(|p| (size(&p.1), p.0)).collect();
        large.retain(|(size, _)| *size > SMALL);
        large.sort_by(|a, b| b.0.total_cmp(&a.0));
        wants.extend(large.iter().take(LARGE).map(|p| (p.1, Detail::Screen)));
        wants
    }

    /// Draws the title and captions, as far as they aren't what they were. Returns
    /// whether some are left for the next frame.
    fn write(&mut self, developer: &Developer, design: &Design) -> bool {
        let captions = self.pieces.iter().filter_map(|(photo, piece)| {
            let [_, _, width, height] = piece.caption()?.map(|v| v * self.view.scale);
            let text = self.text(*photo).to_owned();
            Some((*photo, (text, width as u32, height as u32)))
        });
        let captions: Vec<_> = captions.collect();
        let written = (design.title.clone(), self.view.scale as u32);
        let same = |(photo, wanted): &(u32, (String, u32, u32))| {
            self.drawn
                .get(photo)
                .is_some_and(|drawn| drawn.0 == *wanted)
        };
        if self.written.as_ref() == Some(&written)
            && self.drawn.len() == captions.len()
            && captions.iter().all(same)
        {
            return false;
        }
        let mut before = std::mem::take(&mut self.drawn);
        let (mut left, mut is_waiting) = (WRITTEN, false);
        for (photo, wanted) in captions {
            let drawn = before.remove(&photo);
            let is_right = drawn.as_ref().is_some_and(|drawn| drawn.0 == wanted);
            let drawn = if is_right {
                drawn
            } else if left > 0 {
                left -= 1;
                let words = caption(&wanted.0, (wanted.1 as f64, wanted.2 as f64));
                Some((wanted, words))
            } else {
                is_waiting = true;
                drawn
            };
            self.drawn.extend(drawn.map(|drawn| (photo, drawn)));
        }
        let [_, _, width, height] = design.title_place().map(|v| v * self.view.scale);
        let title = design
            .has_title()
            .then(|| letters(design.title.trim(), (width, height)));
        let captions = self.drawn.iter();
        let captions = captions.filter_map(|(photo, d)| Some((*photo as usize, d.1.clone()?)));
        let captions: Vec<(usize, Words)> = captions.collect();
        self.paper
            .write(developer, title.flatten().as_ref(), &captions);
        self.written = Some(written);
        is_waiting
    }

    /// Draws all of it on top of what's there. Returns whether there's more to come.
    pub fn paint(
        &mut self,
        developer: &Developer,
        pictures: &mut Pictures,
        encoder: &mut wgpu::CommandEncoder,
        (target, load): (&wgpu::TextureView, wgpu::LoadOp<wgpu::Color>),
    ) -> bool {
        let design = Design {
            shape: self.shape(),
            ..self.state.design.clone()
        };
        let is_waiting = self.write(developer, &design);
        let pieces = self.on_screen().into_iter();
        let on_page = pieces.map(|p| (p.0 as usize, onto_page(p.1, &self.view)));
        let on_page: Vec<(usize, Piece)> = on_page.collect();
        let spread = self.paper.lay(developer, &design, &on_page, &self.view);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("collage"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.paper.draw_page(&mut pass, &spread);
        let plain = Edit::default();
        let held = self.dragged.is_some() as usize;
        let lying = spread.photos.len() - held;
        for (at, laid) in spread.photos.iter().enumerate() {
            if at == lying {
                // The one that's held is above everything.
                self.paper.draw_title(&mut pass, &spread);
                self.paper.draw_outside(&mut pass, &spread);
            }
            let photo = laid.photo as u32;
            let picture = pictures.get(photo);
            self.paper.draw_around(&mut pass, laid, picture.is_some());
            if let Some(picture) = picture {
                let edit = self.edits.get(&photo).unwrap_or(&plain);
                developer.draw(&mut pass, &mut picture.after, edit, laid.place);
            }
        }
        if held == 0 {
            self.paper.draw_title(&mut pass, &spread);
            self.paper.draw_outside(&mut pass, &spread);
        }
        is_waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use pica_edit::Gpu;
    use pica_library::media::Opened;
    use std::sync::Arc;

    const ROOM: (Area, f64, (u32, u32)) = (
        Area {
            x: 0.0,
            y: 40.0,
            width: 1080.0,
            height: 760.0,
        },
        1.0,
        (1300, 800),
    );

    struct Desk {
        making: Making,
        pictures: Pictures,
    }

    impl Desk {
        /// Four photos that can't be opened, which is enough to move them around.
        fn new(kind: Kind) -> Self {
            let format = wgpu::TextureFormat::Rgba8UnormSrgb;
            let developer = Arc::new(Developer::new(&Gpu::new().unwrap(), format));
            let open = |photo, _| -> anyhow::Result<Opened> { bail!("{photo} is broken") };
            let pictures = Pictures::new(&developer, &Arc::default(), open, || {});
            let known = [(1, 1.5), (2, 0.75), (3, 1.0), (4, 1.5)].map(|(photo, shape)| {
                let subject = None;
                (photo, Photo { shape, subject })
            });
            let design = Design {
                kind,
                ..Design::default()
            };
            let known = known.into_iter().collect();
            let photos = vec![1, 2, 3, 4];
            let making = Making::new((photos, Some(1)), design, known, HashMap::new(), &developer);
            let mut desk = Self { making, pictures };
            let state = desk.making.state.clone().arranged(&desk.making.known);
            desk.making.show(state);
            desk
        }

        fn tick(&mut self, seconds: f64) -> bool {
            // In the grid, they're in a row at the top.
            let cell = |photo: u32| {
                (photo < 4).then_some(Area {
                    x: 100.0 * photo as f64,
                    y: 50.0,
                    width: 90.0,
                    height: 90.0,
                })
            };
            self.making.tick(seconds, &mut self.pictures, ROOM, cell)
        }

        fn rest(&mut self) {
            for _ in 0..200 {
                if !self.tick(0.01) {
                    return;
                }
            }
            panic!("it never comes to rest");
        }

        fn place(&self, photo: u32) -> Piece {
            let all = self.making.on_screen();
            all.into_iter().find(|piece| piece.0 == photo).unwrap().1
        }

        fn all(&self) -> Vec<Piece> {
            (1..=4).map(|photo| self.place(photo)).collect()
        }
    }

    fn far(a: &Piece, b: &Piece) -> f64 {
        (a.x - b.x).hypot(a.y - b.y) + (a.width - b.width).abs() + (a.height - b.height).abs()
    }

    #[test]
    fn photos_come_from_the_grid_and_go_back() {
        let mut desk = Desk::new(Kind::Mosaic);
        // They leave once their pictures are there, or it takes too long.
        while !desk.making.opened.is_on() {
            assert!(desk.tick(0.01));
        }
        let first = desk.place(2);
        assert!((first.x - 245.0).abs() < 30.0 && (first.width - 90.0).abs() < 30.0);
        desk.rest();
        let page = desk.making.view;
        assert_eq!(page.there, 1.0);
        for piece in desk.all() {
            let on_page = onto_page(piece, &page);
            assert!((0.0..1.0).contains(&on_page.x) && (0.0..0.67).contains(&on_page.y));
        }
        // The page is as large as it can be, and in the middle.
        assert_eq!((page.x, page.scale), (40.0, 1000.0));
        desk.making.close();
        assert!(desk.making.is_leaving() && !desk.making.is_gone());
        desk.rest();
        assert!(desk.making.is_gone());
        assert!((desk.place(2).x - 245.0).abs() < 1.0);
    }

    #[test]
    fn nothing_jumps_when_something_changes() {
        let mut desk = Desk::new(Kind::Mosaic);
        desk.rest();
        for (kind, shape) in [(Kind::Pile, 1.5), (Kind::Grid, 0.75), (Kind::Feature, 1.5)] {
            let mut state = desk.making.state.clone();
            (state.design.kind, state.design.shape) = (kind, shape);
            let state = state.arranged(&desk.making.known);
            let before = desk.all();
            desk.making.note();
            desk.making.show(state);
            for (a, b) in before.iter().zip(&desk.all()) {
                assert!(far(a, b) < 2.0, "{kind:?}: {a:?} {b:?}");
            }
            // Changed again on the way.
            desk.tick(0.08);
            let halfway = desk.all();
            let turned = desk.making.state.clone();
            desk.making.show(turned);
            for (a, b) in halfway.iter().zip(&desk.all()) {
                assert!(far(a, b) < 2.0, "{kind:?}: {a:?} {b:?}");
            }
            desk.rest();
            assert_eq!(desk.making.state.design.kind, kind);
        }
        // All of it can be undone, and done again.
        for kind in [Kind::Grid, Kind::Pile, Kind::Mosaic, Kind::Mosaic] {
            desk.making.step(true);
            assert_eq!(desk.making.state.design.kind, kind);
        }
        for kind in [Kind::Pile, Kind::Grid, Kind::Feature, Kind::Feature] {
            desk.making.step(false);
            assert_eq!(desk.making.state.design.kind, kind);
        }
    }

    #[test]
    fn photos_can_be_dragged() {
        let mut desk = Desk::new(Kind::Mosaic);
        desk.rest();
        let (one, four) = (desk.place(1), desk.place(4));
        let middle = |piece: &Piece| (piece.x, piece.y);
        assert_eq!(desk.making.hit(middle(&one)), Some(1));
        desk.making.drag(1, middle(&one), middle(&four));
        // It's held small, and the one below is where it would go.
        let held = desk.place(1);
        assert!((held.width - 220.0).abs() < 1e-6, "{held:?}");
        assert_eq!((held.x, held.y), middle(&four));
        assert_eq!(desk.making.over, Some(4));
        // Changing one's mind.
        assert!(desk.making.cancel_drag() && !desk.making.cancel_drag());
        desk.rest();
        assert!(far(&desk.place(1), &one) < 1e-6);
        desk.making.drag(1, middle(&one), middle(&four));
        desk.making.drop();
        assert!(far(&desk.place(1), &held) < 1e-6);
        desk.rest();
        // They have the same shape, so nothing else has changed.
        assert!(far(&desk.place(1), &four) < 1e-6 && far(&desk.place(4), &one) < 1e-6);
        desk.making.step(true);
        desk.rest();
        assert!(far(&desk.place(1), &one) < 1e-6);

        // On a pile, it stays where it's put, on top of the others.
        let mut desk = Desk::new(Kind::Pile);
        desk.rest();
        let (photo, piece) = desk.making.on_screen()[0];
        desk.making.drag(photo, middle(&piece), (500.0, 400.0));
        assert_eq!(desk.making.over, None);
        desk.making.drop();
        desk.rest();
        assert_eq!(desk.making.hit((500.0, 400.0)), Some(photo));
        let now = desk.place(photo);
        assert!((now.x - 500.0).abs() < 1e-6 && (now.y - 400.0).abs() < 1e-6);
        assert_eq!((now.width, now.turn), (piece.width, piece.turn));
    }

    #[test]
    fn a_photo_is_turned_and_resized_by_its_corner() {
        let mut desk = Desk::new(Kind::Pile);
        desk.rest();
        let (photo, piece) = desk.making.on_screen()[3];
        // Not before it's chosen.
        assert!(!desk.making.grab(piece.corners()[1]) && desk.making.knob().is_none());
        desk.making.choose(Some(photo));
        let (_, knob) = desk.making.knob().unwrap();
        assert!(!desk.making.grab((piece.x, piece.y)));
        assert!(desk.making.grab((knob.0 + 3.0, knob.1)) && desk.making.is_turning());

        // Half as far from its middle, and a quarter around it.
        let from = (knob.0 + 3.0 - piece.x, knob.1 - piece.y);
        let to = (piece.x - from.1 / 2.0, piece.y + from.0 / 2.0);
        desk.making.pull(to);
        let now = desk.place(photo);
        assert!((now.x - piece.x).abs() < 1e-6 && (now.y - piece.y).abs() < 1e-6);
        assert!((now.width / piece.width - 0.5).abs() < 0.01, "{now:?}");
        assert!((now.turn - piece.turn - TAU / 4.0).abs() < 1e-6, "{now:?}");
        // It still is at that corner.
        let (_, corner) = desk.making.knob().unwrap();
        assert!((corner.0 - to.0).hypot(corner.1 - to.1) < 4.0);
        // Changing one's mind, and then doing it.
        assert!(desk.making.cancel_drag() && !desk.making.is_turning());
        desk.rest();
        assert!(far(&desk.place(photo), &piece) < 1e-6);
        assert!(desk.making.grab(knob));
        desk.making.pull((knob.0, knob.1 + 60.0));
        desk.making.let_go();
        assert_ne!(desk.place(photo).turn, piece.turn);
        desk.making.step(true);
        desk.rest();
        assert!(far(&desk.place(photo), &piece) < 1e-6);

        // It's easy to get one upright. Keys do the same in steps.
        assert!(desk.making.nudge(photo, 1.0, 0.02 - piece.turn));
        desk.rest();
        assert_eq!(desk.place(photo).turn, 0.0);
        assert!(desk.making.nudge(photo, 1.5, 0.3));
        desk.rest();
        let now = desk.place(photo);
        assert!((now.width / piece.width - 1.5).abs() < 1e-6 && now.turn == 0.3);
        // Below all others, and back.
        assert!(desk.making.raise(photo, false));
        assert_eq!(desk.making.on_screen()[0].0, photo);
        assert!(desk.making.raise(photo, true));
        assert_eq!(desk.making.on_screen()[3].0, photo);
        // Elsewhere, photos lie as they have to.
        let mut desk = Desk::new(Kind::Mosaic);
        desk.rest();
        desk.making.choose(Some(1));
        assert!(desk.making.knob().is_none() && desk.making.outlines()[0].is_chosen);
        assert!(!desk.making.nudge(1, 1.5, 0.3) && !desk.making.raise(1, true));
    }

    #[test]
    fn one_photo_can_lie_below_all_others() {
        for kind in [Kind::Mosaic, Kind::Pile] {
            let mut desk = Desk::new(kind);
            desk.rest();
            desk.making.choose(Some(2));
            let mut state = desk.making.state.clone();
            state.cover(Some(2));
            let state = state.arranged(&desk.making.known);
            desk.making.note();
            desk.making.show(state);
            desk.rest();
            let view = desk.making.view;
            let all = desk.making.on_screen();
            assert_eq!((all.len(), all[0].0), (4, 2));
            // It covers the page, and nothing can be done to it there.
            assert_eq!(all[0].1.width, view.scale);
            assert_eq!(desk.making.chosen(), None);
            let corner = (view.x + 2.0, view.y + 2.0);
            let free = desk.making.hit(corner).is_none();
            assert!(free || kind == Kind::Pile);
            assert!(!free || desk.making.look(corner).unwrap().0 == 2);

            // The others are where they'd be without it.
            let mut state = desk.making.state.clone();
            state.take_out(1);
            state.take_out(3);
            state.take_out(4);
            assert_eq!(state.photos, [2]);
            assert!(!state.design.backdrop && state.lying() == [2]);
            desk.making.step(true);
            assert!(desk.making.state.lying().len() == 4);
        }
    }

    #[test]
    fn what_stands_below_photos_depends_on_the_design() {
        let mut desk = Desk::new(Kind::Sheet);
        let said = |photo: u32| Said {
            date: format!("day {photo}"),
            place: String::new(),
            name: format!("IMG_{photo}"),
        };
        let all = [1, 2, 3].map(|photo| (photo, said(photo)));
        desk.making.hear(all.into_iter().collect());
        assert_eq!((desk.making.text(2), desk.making.text(4)), ("IMG_2", ""));
        let set = |design: &mut Design, captions| design.captions = Some(captions);
        desk.making
            .change(|state| set(&mut state.design, Captions::Date));
        assert_eq!(desk.making.text(2), "day 2");
        desk.making.change(|state| state.design.kind = Kind::Grid);
        assert_eq!(desk.making.text(2), "");
    }

    #[test]
    fn large_pieces_get_better_pictures() {
        let mut desk = Desk::new(Kind::Feature);
        desk.rest();
        desk.making.look_at(ROOM.0, 2.0, ROOM.2);
        let wants = desk.making.wants();
        let thumbs = wants.iter().filter(|want| want.1 == Detail::Thumb);
        assert_eq!(thumbs.count(), 4);
        // Those come first, and then the largest.
        assert_eq!(wants[4], (1, Detail::Screen));
        assert!(wants.len() < 8);
    }
}
