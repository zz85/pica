//! Playing photos: which ones, the controls, and taking over the screen for it.
//! What happens on that screen is in [`crate::slides`].

use crate::{
    culling::part,
    dialog::Dialog,
    music::Heard,
    slides::{Choice, Effect, Phase, SECONDS, Slides},
    system::{self, Awake},
    text,
    window::{BORDER, Pica, SECONDARY, button, called},
};
use gpui::{
    AppContext as _, Bounds, Canvas, Context, Div, FontWeight, IntoElement, MouseButton,
    PathBuilder, Pixels, Point, ScrollEvent, SharedString, Stateful, Task, Window, canvas, div,
    fill, point, prelude::*, px, rgb, rgba, size,
};
use pica_edit::Depth;
use pica_library::{Flag, HAS_VIDEOS, Model, Part, Readiness, Show};
use std::{
    sync::Arc,
    time::{Duration, SystemTime},
};

/// What the catalog calls the choices.
const EFFECT: &str = "slideshow effect";
const STAY: &str = "slideshow seconds";
const SHUFFLED: &str = "slideshow shuffled";
const DEEP: &str = "slideshow in 3D";
const FULL: &str = "slideshow full screen";

/// Which photos are played.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum What {
    #[default]
    All,
    /// Those with a star or a pick.
    Highlights,
    Selected,
}

/// Says how near everything in a photo is.
type Gauge = dyn Fn(u32) -> anyhow::Result<Depth> + Send + Sync;
/// What was opened for that, and whether it's for a video.
type Awaited = (Part, Show, bool);

/// What a slideshow needs the model for that knows how near things are.
enum Wish {
    /// Depth for whatever effect there is.
    Depth,
    Effect(Effect),
}

#[derive(Default)]
pub struct Playback {
    /// An event or album that was only opened to be played. It hasn't arrived yet.
    awaited: Option<Awaited>,
    /// Goes back to where it was opened.
    returns: bool,
    what: What,
    /// How many highlights and selected photos there are to choose from.
    highlights: usize,
    selected: usize,
    /// It has the screen.
    began: bool,
    looking: Option<Task<()>>,
    measuring: Option<Task<()>>,
    /// It has a model open, so it's kept for as long as photos are shown.
    gauge: Option<Arc<Gauge>>,
    /// Whether its photos are to have depth.
    deep: bool,
    /// It only waits for an answer.
    resumes: bool,
    /// What the user chose before they were asked.
    wanted: Option<Wish>,
    waking: Option<Task<()>>,
    /// There's nothing but photos, not even the pointer.
    bare: bool,
    /// Where the pointer was. Not every event means that somebody moved it.
    pointer: Option<Point<Pixels>>,
    /// When the photo that's up was taken, in words.
    date: Option<(u32, SharedString)>,
    describing: Option<Task<()>>,
    awake: Option<Awake>,
    /// It covers the whole screen, if nothing else does.
    full: bool,
    /// Which effects there are to choose from, if it's not those around the one it has.
    pub group: Option<usize>,
    /// The user is looking for music.
    pub choosing: bool,
    pub heard: Option<Heard>,
}

/// For putting photos in another order every time.
pub fn seed() -> u64 {
    let clock = SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default();
    clock.as_nanos() as u64
}

/// While the app works by itself, the user's screen and pointer are left alone.
pub const ALONE: bool = cfg!(feature = "shot");

impl Pica {
    /// Whether there's a slideshow, or one about to start.
    pub fn is_showing(&self) -> bool {
        let stage = self.stage.borrow();
        stage
            .show
            .as_ref()
            .is_some_and(|s| s.phase < Phase::Leaving)
    }

    /// Whether a slideshow plays, and isn't paused.
    #[cfg(feature = "shot")]
    pub fn is_show_moving(&self) -> bool {
        let stage = self.stage.borrow();
        let show = stage.show.as_ref();
        show.is_some_and(|show| show.has_screen() && show.is_playing())
    }

    /// The photo that a slideshow is at.
    pub fn slide(&self) -> Option<u32> {
        let stage = self.stage.borrow();
        let show = stage.show.as_ref().filter(|show| show.has_screen());
        show.and_then(Slides::photo)
    }

    pub fn with_show(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Slides)) {
        if let Some(show) = &mut self.stage.borrow_mut().show {
            change(show);
        }
        cx.notify();
    }

    pub fn choice(&self) -> Choice {
        let setting = |name| self.library.setting(name).unwrap_or_default();
        let (effect, seconds) = (setting(EFFECT), setting(STAY).parse().ok());
        let known = |effect_of: &Effect| effect_of.name() == effect;
        let effect = Effect::all().find(known).unwrap_or_default();
        let deep = self.wants_depth() || effect == Effect::Perspective;
        Choice {
            effect,
            seconds: seconds.filter(|s| SECONDS.contains(s)).unwrap_or(5.0),
            shuffled: setting(SHUFFLED) == "on",
            deep: deep && self.status.model(Model::Depth) == Readiness::Ready,
        }
    }

    fn wants_depth(&self) -> bool {
        self.library.setting(DEEP).as_deref() == Some("on")
    }

    pub fn set_depth(&mut self, on: bool, cx: &mut Context<Self>) {
        self.library
            .set_setting(DEEP, if on { "on" } else { "off" });
        let choice = self.choice();
        self.play.deep = choice.deep;
        self.with_show(cx, |show| show.choose(choice));
    }

    /// Lets what's near move further than what's far away, or not. That needs a model, which
    /// the user may not want.
    pub fn toggle_depth(&mut self, cx: &mut Context<Self>) {
        match self.status.model(Model::Depth) {
            Readiness::Missing => self.ask_for_depth(Wish::Depth, cx),
            _ if self.choice().effect == Effect::Perspective => {
                self.say("This effect is always in 3D", cx);
            }
            Readiness::Coming(_) => {
                self.library.stop_model(Model::Depth);
                self.set_depth(false, cx);
                self.say("Slideshows stay flat", cx);
            }
            Readiness::Ready => {
                let on = !self.wants_depth();
                self.set_depth(on, cx);
                let words = match (on, self.choice().effect.can_be_deep()) {
                    (false, _) => "Slideshows are flat now",
                    (_, true) => "Slideshows are in 3D now",
                    (_, false) => "Slideshows are in 3D now, but not with this effect",
                };
                self.say(words, cx);
            }
        }
    }

    /// Asks for the model that knows how near everything is. An effect may need it.
    fn ask_for_depth(&mut self, wish: Wish, cx: &mut Context<Self>) {
        let mut plays = false;
        self.with_show(cx, |show| {
            plays = show.is_playing();
            show.play(false);
        });
        (self.play.resumes, self.play.wanted) = (plays, Some(wish));
        self.dialog = Some(Dialog::Model(Model::Depth));
    }

    /// The user wants the model, so that's on its way.
    pub fn expect_depth(&mut self, cx: &mut Context<Self>) {
        match self.play.wanted.take() {
            Some(Wish::Effect(effect)) => self.take_effect(effect, cx),
            Some(Wish::Depth) => self.set_depth(true, cx),
            // It's for a photo that somebody edits.
            None => self.begin_choosing_focus(cx),
        }
        self.resume_show(cx);
    }

    /// Goes on with a slideshow that waited for an answer.
    pub fn resume_show(&mut self, cx: &mut Context<Self>) {
        self.play.wanted = None;
        if std::mem::take(&mut self.play.resumes) {
            self.with_show(cx, |show| show.play(true));
        }
    }

    pub fn choose_slides(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Choice)) {
        let mut choice = self.choice();
        change(&mut choice);
        self.library.set_setting(EFFECT, choice.effect.name());
        self.library.set_setting(STAY, &choice.seconds.to_string());
        let shuffled = if choice.shuffled { "on" } else { "off" };
        self.library.set_setting(SHUFFLED, shuffled);
        self.with_show(cx, |show| show.choose(choice));
    }

    /// The next effect, or the one before. Nobody is asked anything on the way.
    pub fn turn_effect(&mut self, by: isize, cx: &mut Context<Self>) {
        let mut effect = self.choice().effect.beside(by);
        if effect == Effect::Perspective && !self.has_depth() {
            effect = effect.beside(by);
        }
        self.choose_effect(effect, cx);
    }

    /// Whether the model is there that knows how near everything is.
    pub fn has_depth(&self) -> bool {
        self.status.model(Model::Depth) == Readiness::Ready
    }

    pub fn choose_effect(&mut self, effect: Effect, cx: &mut Context<Self>) {
        let model = self.status.model(Model::Depth);
        if effect == Effect::Perspective && model == Readiness::Missing {
            return self.ask_for_depth(Wish::Effect(effect), cx);
        }
        self.take_effect(effect, cx);
    }

    fn take_effect(&mut self, effect: Effect, cx: &mut Context<Self>) {
        self.play.group = None;
        self.choose_slides(cx, |choice| choice.effect = effect);
    }

    /// Photos stay longer, or not as long.
    pub fn change_pace(&mut self, longer: bool, cx: &mut Context<Self>) {
        self.choose_slides(cx, |choice| {
            let at = SECONDS.iter().position(|s| *s == choice.seconds);
            let at = at.unwrap_or(0);
            let to = if longer { at + 1 } else { at.saturating_sub(1) };
            choice.seconds = SECONDS[to.min(SECONDS.len() - 1)];
        });
    }

    pub fn shuffle(&mut self, cx: &mut Context<Self>) {
        self.choose_slides(cx, |choice| choice.shuffled = !choice.shuffled);
    }

    /// Whether all photos of a slideshow are seen on their wall, from afar.
    pub fn is_far(&self) -> bool {
        let stage = self.stage.borrow();
        let show = stage.show.as_ref();
        show.is_some_and(|show| show.has_screen() && show.is_far())
    }

    /// Steps back from the wall with all photos, or goes on. Other effects make way for it.
    pub fn show_wall(&mut self, cx: &mut Context<Self>) {
        if !self.is_showing() {
            // It begins like that.
            self.choose_effect(Effect::Wall, cx);
            return self.prepare_to_play(false, cx);
        }
        if self.is_far() {
            return self.with_show(cx, |show| show.come_back(false));
        }
        if self.choice().effect != Effect::Wall {
            self.choose_effect(Effect::Wall, cx);
        }
        self.with_show(cx, Slides::stand_back);
    }

    pub fn step_on_wall(&mut self, way: (i32, i32), cx: &mut Context<Self>) {
        self.with_show(cx, |show| show.step(way));
    }

    pub fn pause_show(&mut self, cx: &mut Context<Self>) {
        self.with_show(cx, |show| show.play(!show.is_playing()));
    }

    /// Plays what's selected if that's several photos, or else everything on screen,
    /// from the photo that's open or selected. An event or album is opened first.
    pub fn play(&mut self, cx: &mut Context<Self>) {
        match self.is_showing() {
            true => self.stop_show(false, cx),
            false => self.prepare_to_play(false, cx),
        }
    }

    /// Does what comes before a slideshow, or before a video of one.
    pub fn prepare_to_play(&mut self, movie: bool, cx: &mut Context<Self>) {
        self.finish_typing(false, cx);
        if self.editing.crop.is_some() {
            self.finish_cropping(true, cx);
        }
        self.commit(cx);
        if !self.is_overview() {
            return self.start_show(movie, cx);
        }
        let card = {
            let stage = self.stage.borrow();
            let selection = &stage.grid.selection;
            let chosen = selection.cursor().filter(|p| selection.contains(*p));
            chosen.or_else(|| self.view.photos.get(stage.first() as usize).copied())
        };
        let Some(card) = card else { return };
        match self.albums_shown() {
            Some(_) => self.open_album(card, cx),
            None => self.open_event(card, cx),
        }
        let (_, part, show) = self.library.shown();
        self.play.awaited = Some((part, show, movie));
    }

    /// Plays what's in the tray, and shows that behind it.
    pub fn play_tray(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.deselect(cx);
        self.show_tray(None, cx);
        let (_, part, show) = self.library.shown();
        self.play.awaited = Some((part, show, false));
        self.play_awaited(cx);
    }

    /// Starts once an event or album has been opened for that.
    pub fn play_awaited(&mut self, cx: &mut Context<Self>) {
        let Some((part, show, movie)) = &self.play.awaited else {
            return;
        };
        let (_, wanted, how) = self.library.shown();
        if (&wanted, &how) != (part, show) {
            // The user went somewhere else.
            self.play.awaited = None;
        } else if (&self.view.part, &self.view.show) == (part, show) && !self.view.photos.is_empty()
        {
            let movie = *movie;
            self.play.awaited = None;
            self.start_show(movie, cx);
            self.play.returns = self.is_showing();
        }
    }

    /// Plays what's on screen, or asks about a video of that.
    fn start_show(&mut self, movie: bool, cx: &mut Context<Self>) {
        let what = match self.is_choice() {
            true => What::Selected,
            false => What::All,
        };
        let (list, at) = self.playlist(what);
        if list.is_empty() {
            return self.say("There's nothing to play here", cx);
        }
        if movie {
            return self.ask_movie(list, self.choice().shuffled, false, cx);
        }
        let about = self.library.teller();
        let show = Slides::new(list, at, self.choice(), seed(), about);
        self.play = Playback {
            what,
            deep: self.choice().deep,
            selected: match what {
                What::Selected => show.place().1,
                _ => 0,
            },
            ..Playback::default()
        };
        self.with_stage(cx, |stage| stage.play(show));
        self.count_highlights();
    }

    /// Photos can become one while they're up.
    pub fn count_highlights(&mut self) {
        if self.is_showing() {
            self.play.highlights = self.playlist(What::Highlights).0.len();
        }
    }

    /// The photos to play and the one to start with. An event or album is told
    /// from beginning to end. Of a whole library, the newest event is first, and
    /// each of them is in the order in which it happened.
    fn playlist(&self, what: What) -> (Vec<u32>, usize) {
        let stage = self.stage.borrow();
        let (view, selection) = (&self.view, &stage.grid.selection);
        let (marks, filter) = (self.library.marks(), self.library.filter());
        // Rejected photos aren't for showing around, unless that's the point.
        let rejects = filter.flag == Some(Flag::Reject);
        let plays = |photo: u32| match what {
            What::Selected => selection.contains(photo),
            What::All => rejects || marks.get(photo).flag() != Flag::Reject,
            What::Highlights => {
                let mark = marks.get(photo);
                mark.flag() == Flag::Pick || mark.flag() != Flag::Reject && mark.stars() > 0
            }
        };
        let story = matches!(view.show, Show::Event(_)) || matches!(view.part, Part::Album(_));
        let story = story || what == What::Selected;
        let runs: Vec<_> = match story {
            true => std::iter::once(0..view.photos.len() as u32).collect(),
            false => view.events.iter().map(|e| view.positions(e)).collect(),
        };
        let only = selection.cursor().filter(|_| selection.count() == 1);
        let open = stage.viewer.as_ref().filter(|_| stage.is_open());
        let start = open.map(|viewer| viewer.photo).or(only);
        let start = start.or_else(|| {
            let event = view.event_at(stage.first()).filter(|_| !story)?;
            let run = view.positions(event);
            let first = match view.oldest_first {
                true => run.start,
                false => run.end.checked_sub(1)?,
            };
            view.photos.get(first as usize).copied()
        });
        let (mut list, mut at) = (Vec::new(), None);
        for run in runs {
            let mut photos = view.photos[run.start as usize..run.end as usize].to_vec();
            if !view.oldest_first {
                photos.reverse();
            }
            for photo in photos {
                if Some(photo) == start {
                    // Or the next one, if it isn't played itself.
                    at = Some(list.len());
                }
                if plays(photo) {
                    list.push(photo);
                }
            }
        }
        let at = at.filter(|at| *at < list.len());
        (list, at.unwrap_or(0))
    }

    fn play_other(&mut self, what: What, cx: &mut Context<Self>) {
        if what == self.play.what {
            return;
        }
        let (list, at) = self.playlist(what);
        if !list.is_empty() {
            self.play.what = what;
            self.with_show(cx, |show| show.set_list(list, at));
        }
    }

    /// Ends the slideshow at the photo it's at, which may stay open.
    pub fn stop_show(&mut self, open: bool, cx: &mut Context<Self>) {
        let photo = self.slide();
        self.with_show(cx, Slides::stop);
        // It's dark now, so nobody sees this. A filter may have hidden the photo.
        let here = |photo: &u32| self.stage.borrow().grid.position_of(*photo).is_some();
        if let Some(photo) = photo.filter(here) {
            let several = self.stage.borrow().grid.selection.count() > 1;
            match open {
                true => self.open_photo(photo, cx),
                false => self.go_to(photo, !several, cx),
            }
        }
        if self.play.returns && !open {
            self.go_out(cx);
        }
    }

    /// Does what a slideshow needs besides being drawn. `moving` if there's going to
    /// be another frame anyway.
    pub fn follow_show(&mut self, moving: bool, window: &Window, cx: &mut Context<Self>) {
        let Some((phase, plays, hopeless, bare)) = ({
            let stage = self.stage.borrow();
            let show = stage.show.as_ref();
            show.map(|show| {
                let shown = show.controls.is_on() || show.is_far();
                let bare = show.phase == Phase::Playing && !shown;
                (show.phase, show.is_playing(), show.is_hopeless(), bare)
            })
        }) else {
            return;
        };
        match phase {
            Phase::Playing if !self.play.began => {
                self.play.began = true;
                self.play.pointer = Some(window.mouse_position());
            }
            Phase::Leaving => self.play.began = false,
            Phase::Over => {
                self.stage.borrow_mut().show = None;
                if self.play.full {
                    self.fill_screen(false, window);
                }
                self.play = Playback::default();
                cx.notify();
                return;
            }
            _ => {}
        }
        let full = self.play.began && self.wants_full() && !self.play.choosing;
        if full != self.play.full {
            self.play.full = full;
            self.fill_screen(full, window);
        }
        self.follow_music(phase == Phase::Playing, plays);
        if phase == Phase::Playing && hopeless {
            self.stop_show(false, cx);
            self.library
                .warn("None of these photos can be opened now.".into());
            return;
        }
        if bare && !self.play.bare && !ALONE {
            system::hide_mouse();
        }
        self.play.bare = bare;
        let on = phase == Phase::Playing && plays && !ALONE;
        if on != self.play.awake.is_some() {
            self.play.awake = on.then(|| Awake::with_display("Slideshow"));
        }
        self.stage.borrow_mut().notch = system::notch(window);
        self.look_ahead(cx);
        self.measure_ahead(cx);
        self.open_films(cx);
        self.tell_date(cx);
        let wait = {
            let stage = self.stage.borrow();
            let show = stage.show.as_ref().filter(|_| !moving);
            show.and_then(Slides::wait)
        };
        self.play.waking = wait.map(|seconds| {
            let timer = cx
                .background_executor()
                .timer(Duration::from_secs_f64(seconds));
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// Finds out what the next photos are of, so that they can move around that.
    fn look_ahead(&mut self, cx: &mut Context<Self>) {
        if self.play.looking.is_some() {
            return;
        }
        let next = {
            let stage = self.stage.borrow();
            stage.show.as_ref().and_then(Slides::curious)
        };
        let Some(photo) = next else { return };
        let find = self.library.subject_finder();
        let found = cx.background_spawn(async move { find(photo) });
        self.play.looking = Some(cx.spawn(async move |this, cx| {
            // Without a thumbnail, the middle has to do.
            let found = found.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.play.looking = None;
                this.with_show(cx, |show| show.know(photo, found));
            });
        }));
    }

    /// Finds out how near everything is in the photo that's up and the next ones, if that
    /// matters.
    fn measure_ahead(&mut self, cx: &mut Context<Self>) {
        let deep = self.choice().deep;
        let next = {
            let mut stage = self.stage.borrow_mut();
            let Some(show) = &mut stage.show else { return };
            if self.play.deep != deep {
                // The model has come since.
                self.play.deep = deep;
                show.choose(Choice {
                    deep,
                    ..show.choice()
                });
            }
            show.flat()
        };
        let Some(photo) = next.filter(|_| self.play.measuring.is_none()) else {
            return;
        };
        let gauge = self.play.gauge.get_or_insert_with(|| {
            let gauge: Arc<Gauge> = Arc::new(self.library.gauge());
            gauge
        });
        let gauge = gauge.clone();
        let found = cx.background_spawn(async move { gauge(photo) });
        self.play.measuring = Some(cx.spawn(async move |this, cx| {
            // Without a thumbnail, it stays flat.
            let found = found.await.ok();
            let _ = this.update(cx, |this, cx| {
                this.play.measuring = None;
                this.with_show(cx, |show| show.deepen(photo, found));
            });
        }));
    }

    /// Finds out when the photo that's up was taken, while somebody can see that.
    fn tell_date(&mut self, cx: &mut Context<Self>) {
        let on = {
            let stage = self.stage.borrow();
            let show = stage.show.as_ref();
            show.is_some_and(|show| show.controls.is_on())
        };
        let Some(photo) = self.slide().filter(|_| on) else {
            return;
        };
        let known = self.play.date.as_ref().is_some_and(|date| date.0 == photo);
        if known || self.play.describing.is_some() {
            return;
        }
        let describe = self.library.describer();
        let found = cx.background_spawn(async move { describe(photo) });
        self.play.describing = Some(cx.spawn(async move |this, cx| {
            let found = found.await.ok();
            let date = found.and_then(|found| text::details(&found).into_iter().nth(1));
            let _ = this.update(cx, |this, cx| {
                this.play.describing = None;
                this.play.date = Some((photo, date.unwrap_or_default().into()));
                cx.notify();
            });
        }));
    }

    fn wants_full(&self) -> bool {
        self.library.setting(FULL).as_deref() != Some("off") && !self.measuring
    }

    /// Covers the whole screen, or goes back. In a full screen of the user's own,
    /// nothing changes.
    fn fill_screen(&self, full: bool, window: &Window) {
        if !ALONE {
            system::fill_screen(window, full);
        }
    }

    pub fn toggle_full(&mut self, cx: &mut Context<Self>) {
        let full = !self.wants_full();
        self.library
            .set_setting(FULL, if full { "on" } else { "off" });
        self.with_show(cx, Slides::wake);
    }

    /// The black that the app goes away in and comes back from.
    pub fn darkness(&self) -> Option<Div> {
        let stage = self.stage.borrow();
        let show = stage.show.as_ref().filter(|show| !show.has_screen())?;
        let dark = div().absolute().size_full().occlude();
        Some(dark.bg(rgb(0)).opacity(show.darkness()))
    }

    /// What's above the photos of a slideshow.
    pub fn show_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let there = {
            let stage = self.stage.borrow();
            let show = stage.show.as_ref();
            show.map_or(0.0, |show| show.controls.value())
        };
        div()
            .absolute()
            .size_full()
            .occlude()
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    let at = event.position;
                    if this.play.pointer.replace(at) != Some(at) {
                        let all = window.viewport_size();
                        let at = (at.x / all.width, at.y / all.height);
                        this.with_show(cx, |show| {
                            show.look((at.0.into(), at.1.into()));
                            show.wake();
                        });
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.with_show(cx, Slides::click);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let down = f32::from(event.delta.pixel_delta(px(24.0)).y);
                let by = -down / f32::from(window.viewport_size().height);
                this.with_show(cx, |show| show.scroll(by.into()));
            }))
            .children(self.saying().map(|words| {
                let above_controls = div().absolute().left_0().right_0().bottom(px(110.0));
                above_controls.child(words)
            }))
            .when(there > 0.0 && self.dialog.is_none(), |view| {
                view.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom(px(28.0))
                        .flex()
                        .justify_center()
                        .opacity(there)
                        .child(self.slide_controls(cx)),
                )
            })
    }

    fn depth_button(&self) -> Stateful<Div> {
        part("depth", self.with_percent("3D"), self.choice().deep)
    }

    /// How much there is of the model that something needs, while that's on its way.
    fn with_percent(&self, name: &'static str) -> SharedString {
        match self.status.model(Model::Depth) {
            Readiness::Coming(bytes) => {
                let percent = bytes * 100 / Model::Depth.size();
                format!("{name}: {percent} %").into()
            }
            _ => name.into(),
        }
    }

    fn slide_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.choice();
        let (plays, (at, count), photo) = {
            let stage = self.stage.borrow();
            let show = stage.show.as_ref();
            show.map_or((false, (0, 0), None), |show| {
                (show.is_playing(), show.place(), show.photo())
            })
        };
        let date = self.play.date.as_ref().filter(|d| Some(d.0) == photo);
        let number = format!(
            "{} of {}",
            text::thousands(at as u32),
            text::thousands(count as u32)
        );
        let quiet = |words: SharedString| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_color(rgb(SECONDARY))
                .child(words)
        };
        let group = || {
            div()
                .flex()
                .flex_none()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
        };
        let turn = |by: i64| cx.listener(move |this: &mut Self, _, _, cx| this.turn_page(by, cx));
        let upper = div()
            .flex()
            .items_center()
            .gap_2()
            .child(sign("previous", Sign::Back).on_click(turn(-1)))
            .child(
                sign("pause", if plays { Sign::Pause } else { Sign::Play })
                    .on_click(cx.listener(|this, _, _, cx| this.pause_show(cx))),
            )
            .child(sign("next", Sign::On).on_click(turn(1)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_2()
                    .flex()
                    .gap_3()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.heading().0),
                    )
                    .child(quiet(number.into()))
                    .children(date.map(|(_, date)| quiet(date.clone()))),
            )
            .children(HAS_VIDEOS.then(|| {
                button("save video", "Save Video…")
                    .on_click(cx.listener(|this, _, _, cx| this.plan_movie(cx)))
            }))
            .child(
                part("full", "Full Screen", self.wants_full())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_full(cx))),
            )
            .child(button("stop", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.stop_show(false, cx);
            })));
        let shown = self.play.group.unwrap_or(choice.effect.group());
        let groups = Effect::GROUPS.iter().enumerate().map(|(at, (name, _))| {
            // Blue is for what it does, and not for where to look for more.
            part(name, *name, false)
                .when(at == shown, |tab| {
                    tab.bg(rgb(BORDER)).text_color(rgb(0xffffff))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.play.group = Some(at);
                    this.with_show(cx, Slides::wake);
                }))
        });
        let effects = Effect::GROUPS[shown].1.iter().map(|&effect| {
            let name = match effect == Effect::Perspective {
                true => self.with_percent(effect.name()),
                false => effect.name().into(),
            };
            part(effect.name(), name, effect == choice.effect)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_effect(effect, cx)))
        });
        let effects = div().flex().child(group().children(effects));
        let pace =
            |longer| cx.listener(move |this: &mut Self, _, _, cx| this.change_pace(longer, cx));
        let mut lists = vec![(What::All, "all", "All")];
        if self.play.highlights > 0 {
            lists.push((What::Highlights, "highlights", "Highlights"));
        }
        if self.play.selected > 0 {
            lists.push((What::Selected, "selected", "Selected"));
        }
        let several = lists.len() > 1;
        let lists = lists.into_iter().map(|(what, id, name)| {
            part(id, name, what == self.play.what)
                .on_click(cx.listener(move |this, _, _, cx| this.play_other(what, cx)))
        });
        let lower = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y(px(8.0))
            .child(group().children(groups))
            .child(
                group()
                    .items_center()
                    .child(part("quicker", "−", false).on_click(pace(false)))
                    .child(
                        div()
                            .w(px(30.0))
                            .flex()
                            .justify_center()
                            .child(format!("{} s", choice.seconds)),
                    )
                    .child(part("slower", "+", false).on_click(pace(true))),
            )
            .child(
                part("shuffle", "Shuffle", choice.shuffled)
                    .on_click(cx.listener(|this, _, _, cx| this.shuffle(cx))),
            )
            .children(choice.effect.has_choice_of_depth().then(|| {
                self.depth_button()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_depth(cx)))
            }))
            .children(HAS_VIDEOS.then(|| self.music_buttons(cx)))
            .when(several, |bar| bar.child(group().children(lists)));
        div()
            .id("slideshow")
            .occlude()
            .min_w(px(560.0))
            .p(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .rounded_lg()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgba(0x1a1a1aee))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                let over = *over;
                this.with_show(cx, |show| show.held = over);
            }))
            .child(upper)
            .child(lower)
            .child(effects)
    }
}

#[derive(Clone, Copy)]
pub enum Sign {
    Play,
    Pause,
    Back,
    On,
}

/// A button with a drawing on it. Fonts have these only as emoji.
pub fn sign(id: &'static str, sign: Sign) -> Stateful<Div> {
    let button = button(id, "")
        .px(px(8.0))
        .child(drawing(sign).size(px(10.0)));
    called(button, id)
}

/// Just the drawing.
pub fn drawing(sign: Sign) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_sign(sign, bounds, window),
    )
}

fn paint_sign(sign: Sign, bounds: Bounds<Pixels>, window: &mut Window) {
    let white = rgb(0xffffff);
    let at = |x: f32, y: f32| bounds.origin + point(bounds.size.width * x, bounds.size.height * y);
    let mut bar = |x: f32, width: f32| {
        let bar = Bounds::new(
            at(x, 0.0),
            size(bounds.size.width * width, bounds.size.height),
        );
        window.paint_quad(fill(bar, white));
    };
    let (from, to) = match sign {
        Sign::Pause => {
            bar(0.1, 0.28);
            bar(0.62, 0.28);
            return;
        }
        Sign::Play => (0.12, 1.0),
        Sign::Back => {
            bar(0.0, 0.16);
            (1.0, 0.2)
        }
        Sign::On => {
            bar(0.84, 0.16);
            (0.0, 0.8)
        }
    };
    let mut path = PathBuilder::fill();
    path.move_to(at(from, 0.0));
    path.line_to(at(to, 0.5));
    path.line_to(at(from, 1.0));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, white);
    }
}
