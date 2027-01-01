//! Making one picture of several photos: what can be done to it. How it moves and is
//! drawn is in [`crate::making`], and its panel in [`crate::craft`].

use crate::{
    drag::Drag,
    editing::Field,
    gather::Gathering,
    making::{Known, Making, Past, Said, State},
    text,
    window::{Pica, choose},
};
use gpui::{
    AppContext as _, Bounds, Context, MouseDownEvent, PathPromptOptions, Pixels, Point, Task,
};
use pica_edit::{
    Edit,
    collage::{Border, Captions, Design, Kind, LONGEST, Layout, MOST, Part as Seen, Photo},
};
use pica_library::{
    Collage, Flag, Part, Show, catalog::Description, dates, places::places, subject::Subject,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// What the catalog calls what was chosen last.
const SETTING: &str = "collage";
/// Shapes of a page, wide or turned. Prints are measured in inches.
pub const PAGES: [(&str, f64); 7] = [
    ("4×6", 1.5),
    ("5×7", 1.4),
    ("8×10", 1.25),
    ("A4", std::f64::consts::SQRT_2),
    ("4:3", 4.0 / 3.0),
    ("16:9", 16.0 / 9.0),
    ("Square", 1.0),
];
/// Those that a new collage can have, the usual ones first.
const FIRST: [f64; 7] = [1.5, 2.0 / 3.0, 4.0 / 3.0, 0.75, 1.0, 16.0 / 9.0, 9.0 / 16.0];
pub const PAPERS: [[u8; 3]; 6] = [
    [255, 255, 255],
    [243, 238, 227],
    [168, 170, 172],
    [58, 66, 78],
    [26, 26, 26],
    [0, 0, 0],
];

pub const BORDERS: [(&str, Border); 3] = [
    ("None", Border::None),
    ("White", Border::White),
    ("Polaroid", Border::Polaroid),
];
pub const CAPTIONS: [(&str, Captions); 4] = [
    ("None", Captions::None),
    ("Date", Captions::Date),
    ("Place", Captions::Place),
    ("Name", Captions::Name),
];
/// The shortest side of a page that's worth saving, in pixels. Anything less is taken
/// as inches or so, which only tell the shape.
const SMALLEST: f64 = 200.0;
/// A page isn't longer than this, compared to how wide it is.
const NARROWEST: f64 = 5.0;
/// How much a key turns and resizes a photo of a pile.
const TURN: f64 = std::f64::consts::PI / 36.0;
const GROW: f64 = 1.1;

/// What's changed by dragging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dial {
    Space,
    Round,
}

/// How large a page is to be.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PageSize {
    /// As large as the photos allow.
    Own,
    Shape(f64),
    /// The longest side in pixels.
    Long(u32),
    Exact(f64, u32),
}

impl PageSize {
    /// From what the user typed, such as `1920x1080`, `3000` or `8 x 10`.
    fn read(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        if text.is_empty() || text.starts_with("auto") {
            return Some(Self::Own);
        }
        let numbers = text.split(|c: char| !c.is_ascii_digit() && c != '.');
        let numbers: Vec<f64> = numbers.filter_map(|n| n.parse().ok()).collect();
        let long = |side: f64| (side.round() as u32).min(LONGEST);
        match numbers[..] {
            [side] if side >= SMALLEST => Some(Self::Long(long(side))),
            [width, height] if width > 0.0 && height > 0.0 => {
                let shape = (width / height).clamp(1.0 / NARROWEST, NARROWEST);
                Some(match width.min(height) >= SMALLEST {
                    true => Self::Exact(shape, long(width.max(height))),
                    false => Self::Shape(shape),
                })
            }
            _ => None,
        }
    }
}

/// The size of the file in pixels, if that was typed.
pub fn page_size(design: &Design) -> Option<String> {
    let (width, height) = design.page();
    let longest = design.pixels? as f64;
    let [width, height] = [width, height].map(|side| (side * longest).round());
    Some(format!("{width} × {height}"))
}

impl Dial {
    fn of(self, design: &mut Design) -> &mut f64 {
        match self {
            Self::Space => &mut design.space,
            Self::Round => &mut design.round,
        }
    }
}

/// What happens around a collage in the making.
#[derive(Default)]
pub struct Workshop {
    /// What it'll be once it's laid out.
    pub planned: Option<State>,
    planning: Option<Task<()>>,
    /// Waits for a moment without changes.
    pub keeping: Option<Task<()>>,
    looking: Option<Task<()>>,
    /// The next click on a photo is for its color.
    pub picking: bool,
    finding: Option<Task<()>>,
    /// The photo that was pressed on.
    pressed: Option<u32>,
    /// The title before it was changed.
    title: String,
    pub saving: bool,
    pub saved: Option<PathBuf>,
    /// While photos are being chosen for one.
    pub gathering: Option<Gathering>,
}

impl Workshop {
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.planning.is_some() || self.looking.is_some() || self.finding.is_some() || self.saving
    }
}

/// How a design is remembered. Its page suits the photos, and its title is new.
fn remember(design: &Design) -> String {
    let own = Design::default();
    let design = Design {
        shape: own.shape,
        title: own.title,
        backdrop: own.backdrop,
        pixels: own.pixels,
        ..design.clone()
    };
    serde_json::to_string(&design).unwrap_or_default()
}

fn recall(text: &str) -> Option<Design> {
    serde_json::from_str(text).ok()
}

/// Where collages are saved unless the user wants them elsewhere. A library that
/// isn't the usual one keeps them for itself.
fn folder_for(library: &Path) -> PathBuf {
    let home = std::env::home_dir().filter(|home| library == home.join(crate::LIBRARY));
    match home {
        Some(home) => home.join("Pictures/Pica/Collages"),
        None => library.join("Collages"),
    }
}

/// What a photo is of, and where on it.
pub fn seen(subject: Subject) -> Seen {
    Seen {
        x: subject.x,
        y: subject.y,
        width: subject.width,
        height: subject.height,
    }
}

/// All it takes to draw one. `text` is what's written below a photo.
pub fn finished(state: &State, known: &Known, text: impl Fn(u32) -> String) -> Collage {
    let State { photos, design, .. } = state.clone();
    let place = |photo| photos.iter().position(|p| *p == photo);
    let pieces = state.pieces(known).into_iter();
    let pieces = pieces.filter_map(|(photo, piece)| Some((place(photo)?, piece)));
    let captions = photos.iter().map(|photo| text(*photo));
    Collage {
        pieces: pieces.collect(),
        captions: captions.enumerate().collect(),
        photos,
        design,
        letters: pica_grid::text::letters,
        caption: pica_grid::text::caption,
        draft: None,
    }
}

/// What can be written below a photo.
pub fn say(photo: &Description) -> Said {
    let path = photo.copies.first().map_or("", |copy| &copy.path);
    let name = path.rsplit('/').next().unwrap_or_default();
    let name = name.rsplit_once('.').map_or(name, |name| name.0);
    let position = photo.details.latitude.zip(photo.details.longitude);
    let town = position.and_then(|(lat, long)| places().town_at((lat as f32, long as f32)));
    let place = |town| format!("{}, {}", places().name(town), places().country(town));
    Said {
        date: text::day(dates::day(photo.taken)),
        place: town.map(place).unwrap_or_default(),
        name: name.to_owned(),
    }
}

impl Pica {
    /// Whether there's a collage in the making, and not on its way out.
    pub fn is_making(&self) -> bool {
        let stage = self.stage.borrow();
        stage
            .making
            .as_ref()
            .is_some_and(|making| !making.is_leaving())
    }

    fn with_making(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Making)) {
        if let Some(making) = &mut self.stage.borrow_mut().making {
            change(making);
        }
        cx.notify();
    }

    pub fn making_state(&self) -> Option<State> {
        let stage = self.stage.borrow();
        stage.making.as_ref().map(|making| making.state.clone())
    }

    /// Starts one with the selected photos. If there aren't several, the user can
    /// choose them first.
    pub fn make_collage(&mut self, cx: &mut Context<Self>) {
        if self.is_gathering() {
            return;
        }
        self.commit(cx);
        if self.is_overview() && self.stage.borrow().grid.selection.count() > 0 {
            // Of an album or event, but which of its photos?
            self.open_selected(cx);
        }
        let photos = match self.targets() {
            // They were put there for something like this.
            none if none.is_empty() => self.tray_photos(),
            photos => photos,
        };
        self.collage_of(photos, cx);
    }

    /// Makes a collage of photos, or lets the user choose more if that isn't enough.
    pub fn collage_of(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        if photos.len() < 2 {
            return self.gather(photos, None, cx);
        }
        if photos.len() > MOST {
            return self.say(format!("There's room for {MOST} photos on a collage"), cx);
        }
        self.start_collage(self.as_it_happened(photos), cx);
    }

    /// A collage tells what happened from beginning to end.
    pub fn as_it_happened(&self, mut photos: Vec<u32>) -> Vec<u32> {
        photos.sort_by_key(|photo| (self.library.taken(*photo), *photo));
        photos
    }

    /// Puts the collage aside to add photos to it, or take some out.
    pub fn add_photos(&mut self, cx: &mut Context<Self>) {
        self.finish_typing(true, cx);
        self.keep_collage(false);
        let past = {
            let stage = self.stage.borrow();
            stage.making.as_ref().map(Making::past)
        };
        if let Some(past) = past {
            self.leave_collage(cx);
            self.gather(past.state.photos.clone(), Some(past), cx);
        }
    }

    /// Goes on with one that was put aside, perhaps with other photos.
    pub fn go_on_with(&mut self, past: Past, photos: Option<Vec<u32>>, cx: &mut Context<Self>) {
        let all: Vec<u32> = match &photos {
            Some(photos) => photos.iter().chain(&past.state.photos).copied().collect(),
            None => past.state.photos.clone(),
        };
        let (known, edits) = self.facts(&all);
        self.workshop = Workshop::default();
        let state = past.state.clone();
        self.with_stage(cx, |stage| stage.make_again(past, known, edits));
        match photos {
            Some(photos) => {
                self.with_making(cx, Making::note);
                self.plan_again(cx, |state| state.choose(photos));
            }
            None => self.with_making(cx, |making| making.show(state)),
        }
        self.look_for_subjects(cx);
    }

    /// What has to be known about photos to lay them out and draw them.
    pub fn facts(&self, photos: &[u32]) -> (HashMap<u32, Photo>, HashMap<u32, Edit>) {
        let known = photos.iter().map(|&photo| {
            let shape = self.library.shape(photo) as f64;
            let known = Photo {
                shape: if shape > 0.0 { shape } else { 1.5 },
                subject: None,
            };
            (photo, known)
        });
        let edits = photos.iter().map(|photo| (*photo, self.edit_of(*photo)));
        let edits = edits.filter(|(_, edit)| !edit.is_default());
        (known.collect(), edits.collect())
    }

    /// Starts one with these photos, in this order.
    pub fn start_collage(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.close_photo(cx);
        }
        let marks = self.library.marks();
        let worth = |photo: &u32| {
            let mark = marks.get(*photo);
            (mark.flag() == Flag::Pick, mark.stars())
        };
        // If one is to be large, it's the best of them.
        let best = photos.iter().map(worth).max();
        let large = photos
            .iter()
            .copied()
            .find(|photo| Some(worth(photo)) == best);

        let design = self.library.setting(SETTING);
        let mut design = design.and_then(|text| recall(&text)).unwrap_or_default();
        let (known, edits) = self.facts(&photos);
        let facts: Vec<Photo> = photos.iter().map(|photo| known[photo]).collect();
        self.workshop = Workshop::default();
        let find = {
            let design = design.clone();
            cx.background_spawn(async move { Layout::best_shape(&facts, &design, &FIRST) })
        };
        self.workshop.planning = Some(cx.spawn(async move |this, cx| {
            let shape = find.await;
            let _ = this.update(cx, |this, cx| {
                design.shape = shape.unwrap_or(1.5);
                this.with_stage(cx, |stage| {
                    stage.make((photos, large), design, known, edits)
                });
                this.plan(cx, |_| {});
                this.look_for_subjects(cx);
            });
        }));
    }

    /// Changes something that needs another layout.
    fn plan(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut State)) {
        let known = {
            let stage = self.stage.borrow();
            let making = stage.making.as_ref();
            making.map(|making| (making.known.clone(), making.state.clone()))
        };
        let Some((known, now)) = known else { return };
        let mut state = self.workshop.planned.take().unwrap_or(now);
        change(&mut state);
        self.workshop.planned = Some(state.clone());
        self.collage_changed(cx);
        let found = cx.background_spawn(async move { state.arranged(&known) });
        self.workshop.planning = Some(cx.spawn(async move |this, cx| {
            let state = found.await;
            let _ = this.update(cx, |this, cx| {
                (this.workshop.planned, this.workshop.planning) = (None, None);
                this.with_making(cx, |making| {
                    if making.is_laid_out() {
                        making.note();
                    }
                    if making.kept.state.is_none() {
                        making.kept.state = Some(state.clone());
                    }
                    making.show(state);
                });
                this.collage_changed(cx);
            });
        }));
    }

    /// Finds out what the photos are of, so that it isn't cropped away, and what can
    /// be written below them.
    fn look_for_subjects(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.making_state() else {
            return;
        };
        let describe = self.library.describer();
        let photos = state.photos.clone();
        let said = cx.background_spawn(async move {
            // macOS takes 20 ms to load a font, which would be missed on screen.
            pica_grid::text::caption("A", (9.0, 9.0));
            let about = |photo: u32| Some((photo, say(&describe(photo).ok()?)));
            photos.into_iter().filter_map(about).collect()
        });
        let find = self.library.subject_finder();
        let found = cx.background_spawn(async move {
            // Without a thumbnail, the middle has to do.
            let part = |photo: u32| Some((photo, seen(find(photo).ok()??)));
            let photos = state.photos.into_iter();
            photos.filter_map(part).collect::<Vec<_>>()
        });
        self.workshop.looking = Some(cx.spawn(async move |this, cx| {
            let said = said.await;
            let heard = this.update(cx, |this, cx| {
                this.with_making(cx, |making| making.hear(said));
            });
            if heard.is_err() {
                return;
            }
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.workshop.looking = None;
                this.with_making(cx, |making| making.know(found));
            });
        }));
    }

    /// Goes back to the photos. The collage is kept for later.
    pub fn close_collage(&mut self, cx: &mut Context<Self>) {
        self.finish_typing(false, cx);
        self.put_away_collage(cx);
        self.leave_collage(cx);
    }

    fn leave_collage(&mut self, cx: &mut Context<Self>) {
        self.finish_typing(false, cx);
        self.workshop = Workshop::default();
        self.with_making(cx, Making::close);
    }

    /// Changes something that shows at once.
    fn adjust_collage(&mut self, cx: &mut Context<Self>, change: impl Fn(&mut State)) {
        if let Some(planned) = &mut self.workshop.planned {
            change(planned);
        }
        self.collage_changed(cx);
        self.with_making(cx, |making| making.change(change));
    }

    pub fn note_collage(&mut self, cx: &mut Context<Self>) {
        self.with_making(cx, Making::note);
    }

    pub fn shuffle_collage(&mut self, cx: &mut Context<Self>) {
        self.plan(cx, State::shuffle);
    }

    pub fn choose_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.plan_again(cx, |state| state.design.kind = kind);
    }

    pub fn next_kind(&mut self, cx: &mut Context<Self>) {
        self.plan_again(cx, |state| {
            let at = Kind::ALL.iter().position(|k| *k == state.design.kind);
            state.design.kind = Kind::ALL[(at.unwrap_or(0) + 1) % Kind::ALL.len()];
        });
    }

    /// Like [`plan`](Self::plan), but photos that were moved stay about there.
    fn plan_again(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut State)) {
        let known = {
            let stage = self.stage.borrow();
            stage.making.as_ref().map(|making| making.known.clone())
        };
        let waits = self.workshop.planned.is_some();
        self.plan(cx, |state| {
            if let Some(known) = known.filter(|_| !waits) {
                state.keep_places(&known);
            }
            change(state);
        });
    }

    pub fn choose_page(&mut self, shape: f64, cx: &mut Context<Self>) {
        self.plan_again(cx, |state| {
            let wide = state.design.shape >= 1.0;
            state.design.shape = if wide { shape } else { 1.0 / shape };
        });
    }

    pub fn next_page(&mut self, cx: &mut Context<Self>) {
        self.plan_again(cx, |state| {
            let shape = state.design.shape;
            let at = PAGES.iter().position(|page| is_page(shape, page.1));
            let next = PAGES[at.map_or(0, |at| at + 1) % PAGES.len()].1;
            state.design.shape = if shape >= 1.0 { next } else { 1.0 / next };
        });
    }

    pub fn turn_page_around(&mut self, cx: &mut Context<Self>) {
        self.plan_again(cx, |state| state.design.shape = 1.0 / state.design.shape);
    }

    pub fn name_page_size(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.making_state() else {
            return;
        };
        let size = page_size(&state.design).unwrap_or_default();
        self.start_typing(Field::PageSize, size, cx);
    }

    pub fn set_page_size(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(size) = PageSize::read(text) else {
            return self.say("A size is like 1920 × 1080, 3000 or 8 × 10", cx);
        };
        self.plan_again(cx, |state| {
            let design = &mut state.design;
            match size {
                PageSize::Own => design.pixels = None,
                PageSize::Shape(shape) => (design.shape, design.pixels) = (shape, None),
                PageSize::Long(longest) => design.pixels = Some(longest),
                PageSize::Exact(shape, longest) => {
                    (design.shape, design.pixels) = (shape, Some(longest));
                }
            }
        });
    }

    /// A photo on the page may have more or less room with something else around it.
    pub fn choose_border(&mut self, border: Border, cx: &mut Context<Self>) {
        self.note_collage(cx);
        self.adjust_collage(cx, |state| state.design.border = Some(border));
    }

    pub fn next_border(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.making_state() else {
            return;
        };
        let at = BORDERS.iter().position(|b| b.1 == state.design.border());
        let next = BORDERS[at.map_or(0, |at| at + 1) % BORDERS.len()].1;
        self.choose_border(next, cx);
    }

    pub fn toggle_shadow(&mut self, cx: &mut Context<Self>) {
        self.note_collage(cx);
        self.adjust_collage(cx, |state| {
            state.design.shadow = Some(!state.design.shadow());
        });
    }

    pub fn choose_captions(&mut self, captions: Captions, cx: &mut Context<Self>) {
        self.note_collage(cx);
        self.adjust_collage(cx, |state| state.design.captions = Some(captions));
        let nothing = {
            let stage = self.stage.borrow();
            let making = stage.making.as_ref();
            making.is_some_and(|m| m.state.photos.iter().all(|p| m.text(*p).is_empty()))
        };
        if captions == Captions::Place && nothing && self.workshop.looking.is_none() {
            self.say("None of these photos knows where it was taken", cx);
        }
    }

    pub fn next_captions(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.making_state() else {
            return;
        };
        if !state.design.takes_captions() {
            return self.say("Polaroids and contact sheets have room for words", cx);
        }
        let at = CAPTIONS.iter().position(|c| c.1 == state.design.captions());
        let next = CAPTIONS[at.map_or(0, |at| at + 1) % CAPTIONS.len()].1;
        self.choose_captions(next, cx);
    }

    /// Something else than a photo covers the page then.
    pub fn choose_paper(&mut self, paper: [u8; 3], cx: &mut Context<Self>) {
        let covered = self
            .making_state()
            .is_some_and(|state| state.design.backdrop);
        if covered {
            return self.plan_again(cx, |state| {
                state.cover(None);
                state.design.paper = paper;
            });
        }
        self.note_collage(cx);
        self.adjust_collage(cx, |state| state.design.paper = paper);
    }

    /// Lets the user click on a photo, to give its color there to the page.
    pub fn pick_color(&mut self, cx: &mut Context<Self>) {
        self.workshop.picking = !self.workshop.picking;
        cx.notify();
    }

    fn pick_color_at(&mut self, at: (f64, f64), cx: &mut Context<Self>) {
        let seen = {
            let stage = self.stage.borrow();
            stage.making.as_ref().and_then(|making| making.look(at))
        };
        let Some((photo, place)) = seen else { return };
        self.workshop.picking = false;
        let find = self.library.color_finder();
        let found = cx.background_spawn(async move { find(photo, place) });
        self.workshop.finding = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.workshop.finding = None;
                match found {
                    Ok(color) => this.choose_paper(color, cx),
                    Err(_) => this.say("That photo isn't here yet", cx),
                }
            });
        }));
        cx.notify();
    }

    pub fn next_paper(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.making_state() else {
            return;
        };
        let at = PAPERS.iter().position(|p| *p == state.design.paper);
        self.choose_paper(PAPERS[at.map_or(0, |at| at + 1) % PAPERS.len()], cx);
    }

    /// Changes how much space there is, or how round corners are, by a step.
    pub fn turn_dial(&mut self, dial: Dial, up: bool, cx: &mut Context<Self>) {
        self.note_collage(cx);
        let by = if up { 1.0 } else { -1.0 };
        self.adjust_collage(cx, |state| {
            let value = dial.of(&mut state.design);
            *value = (((*value * 20.0).round() + by) / 20.0).clamp(0.0, 1.0);
        });
    }

    pub fn slide_dial(
        &mut self,
        dial: Dial,
        track: Bounds<Pixels>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let part = f32::from(at.x - track.left()) / f32::from(track.size.width).max(1.0);
        self.adjust_collage(cx, |state| {
            *dial.of(&mut state.design) = part.clamp(0.0, 1.0) as f64;
        });
    }

    pub fn undo_collage(&mut self, back: bool, cx: &mut Context<Self>) {
        (self.workshop.planned, self.workshop.planning) = (None, None);
        self.collage_changed(cx);
        self.with_making(cx, |making| making.step(back));
    }

    /// The photo that was clicked, or else the one below the mouse. If there's none,
    /// the user is told how to choose one.
    fn piece(&mut self, cx: &mut Context<Self>) -> Option<u32> {
        let target = {
            let stage = self.stage.borrow();
            stage.making.as_ref().and_then(Making::target)
        };
        if target.is_none() {
            self.say("Click a photo first, or point at it", cx);
        }
        target
    }

    /// Takes out a photo.
    pub fn take_out(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.piece(cx) else {
            return;
        };
        if self
            .making_state()
            .is_some_and(|state| state.photos.len() < 2)
        {
            return;
        }
        self.with_making(cx, |making| {
            making.over = None;
            making.choose(None);
        });
        self.plan_again(cx, |state| state.take_out(photo));
    }

    /// Lets a photo cover the page, below the others.
    pub fn use_as_background(&mut self, cx: &mut Context<Self>) {
        let few = self
            .making_state()
            .is_some_and(|state| state.photos.len() < 2);
        if few {
            return self.say("That takes another photo to lie on it", cx);
        }
        if let Some(photo) = self.piece(cx) {
            self.with_making(cx, |making| {
                making.over = None;
                making.choose(None);
            });
            self.plan_again(cx, |state| state.cover(Some(photo)));
        }
    }

    pub fn make_large(&mut self, cx: &mut Context<Self>) {
        if let Some(photo) = self.piece(cx) {
            self.plan_again(cx, |state| state.make_large(photo));
        }
    }

    /// Puts a photo of a pile above or below all others.
    pub fn raise_piece(&mut self, up: bool, cx: &mut Context<Self>) {
        self.on_pile(cx, |making, photo| making.raise(photo, up));
    }

    /// Turns a photo of a pile by a step, or makes it larger or smaller.
    pub fn turn_piece(&mut self, by: f64, cx: &mut Context<Self>) {
        self.on_pile(cx, |making, photo| making.nudge(photo, 1.0, by * TURN));
    }

    pub fn grow_piece(&mut self, by: i32, cx: &mut Context<Self>) {
        self.on_pile(cx, |making, photo| making.nudge(photo, GROW.powi(by), 0.0));
    }

    fn on_pile(&mut self, cx: &mut Context<Self>, act: impl FnOnce(&mut Making, u32) -> bool) {
        let Some(photo) = self.piece(cx) else {
            return;
        };
        let mut is_pile = false;
        self.with_making(cx, |making| is_pile = act(making, photo));
        if is_pile {
            self.collage_changed(cx);
        } else {
            self.say("Photos can be turned and stacked on a pile", cx);
        }
    }

    pub fn name_collage(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.making_state() else {
            return;
        };
        self.workshop.title = state.design.title.clone();
        // An album or event has a name already.
        let named = matches!(self.view.part, Part::Album(_) | Part::Idea(..))
            || matches!(self.view.show, Show::Event(_));
        let title = match state.design.title.is_empty() {
            true if named => self.heading().0.to_string(),
            _ => state.design.title,
        };
        self.start_typing(Field::Title, title, cx);
    }

    /// Shows what has been typed of a title so far.
    pub fn title_typed(&mut self, cx: &mut Context<Self>) {
        let typing = self.editing.typing.as_ref();
        let Some(typing) = typing.filter(|typing| typing.what == Field::Title) else {
            return;
        };
        let title = typing.text.clone();
        self.adjust_collage(cx, |state| state.design.title = title.clone());
    }

    pub fn set_title(&mut self, title: Option<&str>, cx: &mut Context<Self>) {
        let before = std::mem::take(&mut self.workshop.title);
        self.adjust_collage(cx, |state| state.design.title = before.clone());
        if let Some(title) = title.map(str::trim).filter(|title| *title != before) {
            // There's less room for the photos with one.
            self.plan_again(cx, |state| state.design.title = title.to_owned());
        }
    }

    /// Saves it next to the others.
    pub fn save_collage(&mut self, cx: &mut Context<Self>) {
        self.finish_typing(true, cx);
        if self.can_save() {
            let folder = folder_for(self.library.dir());
            self.save_in(&folder, cx);
        }
    }

    fn can_save(&self) -> bool {
        let is_ready = self.workshop.planned.is_none() && !self.workshop.saving;
        self.making_state().is_some() && is_ready
    }

    fn save_in(&mut self, folder: &Path, cx: &mut Context<Self>) {
        self.keep_collage(true);
        if let Some(collage) = self.finished_collage() {
            self.library
                .set_setting(SETTING, &remember(&collage.design));
            self.library.make_collage(collage, folder);
            (self.workshop.saving, self.workshop.saved) = (true, None);
            cx.notify();
        }
    }

    /// Asks where to save it.
    pub fn save_collage_elsewhere(&mut self, cx: &mut Context<Self>) {
        self.finish_typing(true, cx);
        if !self.can_save() {
            return;
        }
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Save Here".into()),
        };
        choose(options, cx, |this, mut paths, cx| {
            if let Some(folder) = paths.pop() {
                this.save_in(&folder, cx);
            }
        });
    }

    pub fn finished_collage(&self) -> Option<Collage> {
        let stage = self.stage.borrow();
        let making = stage.making.as_ref()?;
        let text = |photo| making.text(photo).to_owned();
        Some(Collage {
            draft: making.kept.draft,
            ..finished(&making.state, &making.known, text)
        })
    }

    /// Finds out whether it has been saved, or why not.
    pub fn follow_collage(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.library.take_made() {
            self.workshop.saving = false;
            if self.is_making() {
                self.workshop.saved = Some(path);
            } else {
                self.say("The collage was saved", cx);
            }
        } else if self.status.error.is_some() {
            self.workshop.saving = false;
        }
    }

    /// Leaves the collage for the folder it was saved in.
    pub fn show_saved_collage(&mut self, cx: &mut Context<Self>) {
        if self.dialog.is_some() {
            return self.show_saved(cx);
        }
        let Some(path) = self.workshop.saved.take() else {
            return self.say("Save it first", cx);
        };
        if let Some(folder) = path.parent() {
            self.library.look_at(folder);
            self.close_collage(cx);
        }
    }

    /// Follows a photo that's dragged.
    pub fn drag_piece(&mut self, start: Point<Pixels>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(photo) = self.workshop.pressed else {
            return;
        };
        let mut stage = self.stage.borrow_mut();
        let (from, to) = (stage.pixels(start), stage.pixels(at));
        let far = (to.0 - from.0).hypot(to.1 - from.1) > 4.0 * stage.room.scale;
        if let Some(making) = &mut stage.making
            && (far || making.is_dragging())
        {
            making.drag(photo, from, to);
        }
        cx.notify();
    }

    /// Lets go of a photo. If it hasn't been moved, it was only clicked.
    pub fn drop_piece(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.workshop.pressed.take() else {
            return;
        };
        let mut moved = false;
        self.with_making(cx, |making| {
            moved = making.is_dragging();
            match moved {
                true => making.drop(),
                false => _ = making.choose(Some(photo)),
            }
        });
        if moved {
            self.collage_changed(cx);
        }
    }

    /// Turns the photo that was clicked, whose corner is held.
    pub fn drag_corner(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let at = self.stage.borrow().pixels(at);
        self.with_making(cx, |making| making.pull(at));
    }

    pub fn drop_corner(&mut self, cx: &mut Context<Self>) {
        self.collage_changed(cx);
        self.with_making(cx, Making::let_go);
    }

    /// Stops what's being done to a photo: dragging it, looking for a color, or having
    /// it chosen. Returns whether there was something.
    pub fn cancel_piece(&mut self, cx: &mut Context<Self>) -> bool {
        self.workshop.pressed = None;
        if std::mem::take(&mut self.workshop.picking) {
            return true;
        }
        let mut was = false;
        self.with_making(cx, |making| {
            was = making.cancel_drag() || making.choose(None)
        });
        was
    }

    pub fn point_at_piece(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let mut stage = self.stage.borrow_mut();
        let at = stage.pixels(at);
        if let Some(making) = &mut stage.making {
            let over = making.hit(at);
            if std::mem::replace(&mut making.over, over) != over {
                cx.notify();
            }
        }
    }

    pub fn press_piece(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.finish_typing(true, cx);
        let at = self.stage.borrow().pixels(event.position);
        if self.workshop.picking {
            return self.pick_color_at(at, cx);
        }
        let (mut grabbed, mut pressed) = (false, None);
        self.with_making(cx, |making| {
            grabbed = making.grab(at);
            pressed = making.hit(at).filter(|_| !grabbed);
            if !grabbed && pressed.is_none() {
                making.choose(None);
            }
        });
        self.workshop.pressed = pressed;
        if grabbed {
            self.start_drag(Drag::Corner, event.position, cx);
        } else if pressed.is_some() {
            self.start_drag(Drag::Piece(event.position), event.position, cx);
        }
    }
}

/// Whether a page has a shape, whichever way it's turned.
pub fn is_page(shape: f64, page: f64) -> bool {
    (shape.max(1.0 / shape) - page).abs() < 0.001
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_design_is_remembered() {
        let design = Design {
            kind: Kind::Sheet,
            space: 0.35,
            round: 0.8,
            paper: [26, 1, 255],
            border: Some(Border::Polaroid),
            shape: 0.75,
            title: "Oslo".into(),
            backdrop: true,
            pixels: Some(3000),
            ..Design::default()
        };
        let back = recall(&remember(&design)).unwrap();
        let wanted = Design {
            shape: 1.5,
            title: String::new(),
            backdrop: false,
            pixels: None,
            ..design
        };
        assert_eq!(back, wanted);
        // What earlier versions wrote.
        for text in ["", "Pile 0.350 0.800 26 1 255", r#"{"kind":"Heap"}"#] {
            assert_eq!(recall(text), None, "{text}");
        }
    }

    #[test]
    fn a_page_can_have_any_size() {
        for (text, size) in [
            ("", Some(PageSize::Own)),
            ("Automatic", Some(PageSize::Own)),
            ("1920x1080", Some(PageSize::Exact(16.0 / 9.0, 1920))),
            (" 1080 × 1350 px", Some(PageSize::Exact(0.8, 1350))),
            ("3000", Some(PageSize::Long(3000))),
            ("90000", Some(PageSize::Long(LONGEST))),
            ("8 x 10", Some(PageSize::Shape(0.8))),
            ("8.5 by 11", Some(PageSize::Shape(8.5 / 11.0))),
            ("1000 : 1", Some(PageSize::Shape(NARROWEST))),
            ("12", None),
            ("0 x 5", None),
            ("large", None),
        ] {
            assert_eq!(PageSize::read(text), size, "{text}");
        }
        let design = Design {
            shape: 0.8,
            pixels: Some(1350),
            ..Design::default()
        };
        assert_eq!(page_size(&design).as_deref(), Some("1080 × 1350"));
        assert_eq!(page_size(&Design::default()), None);
    }

    #[test]
    fn a_library_that_is_not_the_usual_one_keeps_its_collages() {
        let own = Path::new("/tmp/another");
        assert_eq!(folder_for(own), own.join("Collages"));
        let home = std::env::home_dir().unwrap();
        let usual = folder_for(&home.join(crate::LIBRARY));
        assert_eq!(usual, home.join("Pictures/Pica/Collages"));
    }

    #[test]
    fn a_new_page_is_one_of_those_to_choose_from() {
        for shape in FIRST {
            assert!(PAGES.iter().any(|page| is_page(shape, page.1)), "{shape}");
        }
    }
}
