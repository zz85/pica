//! What the mouse and the keys do on the timeline. It works like a map: scrolling
//! up and down zooms, and dragging moves it.

use crate::{
    drag::Drag,
    photo_view::Way,
    stage::Stage,
    text,
    window::{Pica, Step, select},
};
use gpui::{Context, Modifiers, MouseDownEvent, Pixels, Point, ScrollEvent, TouchPhase, px};
use pica_grid::{Caption, Captions, Style, Timeline, Touch, timeline};
use pica_library::{Stack, View};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// A press that moves less than this is a click, in points.
const STILL: f32 = 3.0;
/// How much closer a scroll by a point goes.
const ZOOM: f64 = 0.006;
/// Holding still for this long ends a throw.
const HELD: Duration = Duration::from_millis(60);

/// The timeline or the map in the user's hand.
#[derive(Clone, Copy, Debug)]
pub struct Throw {
    start: Point<Pixels>,
    last: Point<Pixels>,
    modifiers: Modifiers,
    moved: bool,
    /// In pixels per second, to the right and down.
    speed: (f64, f64),
    at: Instant,
}

impl Throw {
    pub fn new(event: &MouseDownEvent) -> Self {
        Self {
            start: event.position,
            last: event.position,
            modifiers: event.modifiers,
            moved: false,
            speed: (0.0, 0.0),
            at: Instant::now(),
        }
    }
}

/// What to call what happened, on the timeline.
pub fn names(view: &Arc<View>) -> Captions {
    let view = view.clone();
    Arc::new(move |number| {
        let event = view.events.get(number as usize);
        let words = |words: Option<&String>| words.cloned().unwrap_or_default();
        Caption {
            title: words(event.and_then(|event| event.name.as_ref())),
            detail: words(event.and_then(|event| event.near.as_ref())),
        }
    })
}

/// What to say about a photo below the mouse.
pub fn details(view: &Arc<View>) -> Captions {
    let view = view.clone();
    Arc::new(move |position| {
        let Some(taken) = view.taken.get(position as usize) else {
            return Caption::default();
        };
        let event = view.event_at(position);
        let place = event.and_then(|event| event.name.clone().or(event.near.clone()));
        let shots = match view.stacks.get(position as usize) {
            Some(Stack::Folded(shots) | Stack::Unfolded(shots)) => Some(format!("{shots} shots")),
            _ => None,
        };
        let more: Vec<String> = place.into_iter().chain(shots).collect();
        Caption {
            title: text::moment(*taken),
            detail: more.join(" · "),
        }
    })
}

impl Pica {
    pub fn is_timeline(&self) -> bool {
        self.stage.borrow().grid.camera.style() == Style::Timeline
    }

    /// Whether it's something that can be moved around, like a map.
    pub fn is_free(&self) -> bool {
        self.is_timeline() || self.is_map()
    }

    fn with_timeline(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Timeline)) {
        self.with_stage(cx, |stage| change(&mut stage.grid.camera.timeline));
    }

    /// The mouse is somewhere else, or not here any more.
    pub fn hover(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.is_free() && self.drag.is_none() {
            self.with_stage(cx, |stage| {
                let at = at.map(|at| stage.in_grid(at));
                let camera = &mut stage.grid.camera;
                match camera.style() {
                    Style::Map => camera.map.point(at),
                    _ => camera.timeline.point(at),
                }
            });
        }
    }

    pub fn press_timeline(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.hover(Some(event.position), cx);
        let twice = event.click_count == 2;
        let ((x, y), touched, overview) = {
            let stage = self.stage.borrow();
            let (x, y) = stage.in_grid(event.position);
            let area = stage.grid.camera.timeline.overview_area();
            ((x, y), stage.grid.touched(x, y), area.contains(x, y))
        };
        match touched {
            Some(Touch::Span(from, to)) if !twice => {
                self.with_timeline(cx, |timeline| timeline.show(from, to));
                return;
            }
            Some(Touch::Moment(time)) if !twice => {
                self.with_timeline(cx, |timeline| timeline.go_to(time as f64));
                return;
            }
            Some(Touch::Strays(there)) if !twice => {
                self.with_timeline(cx, |timeline| timeline.show_strays(there));
                return;
            }
            Some(_) => return,
            None => {}
        }
        if overview {
            match twice {
                true => self.with_timeline(cx, Timeline::show_whole),
                false => self.start_drag(Drag::Overview, event.position, cx),
            }
            return;
        }
        let held = event.modifiers;
        if twice && self.is_gathering() {
            return;
        }
        if twice && !held.shift && !held.platform {
            // The first click has selected it.
            match self.stage.borrow().grid.camera.hit(x, y) {
                Some(_) => {}
                None => {
                    self.stage.borrow_mut().grid.camera.timeline.zoom_to(2.0, x);
                    cx.notify();
                    return;
                }
            }
            self.enter_photo(cx);
            self.look_up(cx);
            return;
        }
        self.start_drag(Drag::Throw(Throw::new(event)), event.position, cx);
    }

    /// Moves the timeline or the map along with the mouse.
    pub fn pull(&mut self, mut throw: Throw, to: Point<Pixels>, cx: &mut Context<Self>) {
        let far = to - throw.start;
        let far = f32::from(far.x).hypot(f32::from(far.y));
        if !throw.moved && far < STILL {
            return;
        }
        let scale = self.stage.borrow().room.scale;
        let by = to - throw.last;
        let by = [by.x, by.y].map(|by| f32::from(by) as f64 * scale);
        let now = Instant::now();
        let seconds = (now - throw.at).as_secs_f64().max(0.002);
        // One movement alone says little about how fast that is.
        let faster = |speed: f64, by: f64| speed * 0.6 + by / seconds * 0.4;
        throw.speed = (faster(throw.speed.0, by[0]), faster(throw.speed.1, by[1]));
        (throw.last, throw.at, throw.moved) = (to, now, true);
        self.drag = Some(Drag::Throw(throw));
        self.with_stage(cx, |stage| {
            let camera = &mut stage.grid.camera;
            match camera.style() {
                Style::Map => camera.map.pan(by[0], by[1]),
                _ => camera.timeline.pan(by[0]),
            }
        });
    }

    /// Selects what was clicked, or lets it go on by itself.
    pub fn let_go(&mut self, throw: Throw, cx: &mut Context<Self>) {
        if throw.moved {
            if throw.at.elapsed() < HELD {
                self.with_stage(cx, |stage| {
                    let camera = &mut stage.grid.camera;
                    let (x, y) = throw.speed;
                    match camera.style() {
                        Style::Map => camera.map.glide(x, y),
                        _ => camera.timeline.glide(x),
                    }
                });
            }
            return;
        }
        let gathers = self.is_gathering();
        let (extend, toggle) = (
            throw.modifiers.shift,
            throw.modifiers.secondary(cx) || gathers,
        );
        let (x, y) = self.stage.borrow().in_grid(throw.start);
        if self.is_map() {
            self.click_map((x, y), extend || toggle, cx);
            self.look_up(cx);
            return;
        }
        self.with_stage(cx, |stage| match stage.grid.camera.hit(x, y) {
            Some(at) => select(stage, at, extend, toggle),
            None if gathers => {}
            None => stage.grid.selection.clear(),
        });
        self.look_up(cx);
    }

    pub fn scroll_map(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let y = f32::from(event.delta.pixel_delta(px(24.0)).y) as f64;
        self.with_stage(cx, |stage| {
            let (at_x, at_y) = stage.in_grid(event.position);
            stage.grid.camera.map.zoom_by((y * ZOOM).exp(), at_x, at_y);
        });
    }

    pub fn scroll_timeline(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(24.0));
        let (mut x, mut y) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.shift {
            // For a wheel that only goes up and down.
            (x, y) = (x + y, 0.0);
        }
        let starts = event.touch_phase == TouchPhase::Started;
        let way = self.gesture.scroll(x, y, starts, Instant::now());
        let zoom = event.modifiers.platform || event.modifiers.control;
        self.with_stage(cx, |stage| {
            let (at, _) = stage.in_grid(event.position);
            let scale = stage.room.scale;
            let timeline = &mut stage.grid.camera.timeline;
            match way {
                _ if zoom => timeline.zoom_by((y as f64 * ZOOM).exp(), at),
                Some(Way::UpDown) => timeline.zoom_by((y as f64 * ZOOM).exp(), at),
                Some(Way::Across) => timeline.pan(x as f64 * scale),
                None => {}
            }
        });
    }

    /// Goes to a place on the overview.
    pub fn scrub_overview(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            let (x, _) = stage.in_grid(to);
            stage.grid.camera.timeline.scrub(x);
        });
    }

    /// All of the timeline or the map, or what was there before.
    pub fn show_all_of_it(&mut self, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            let camera = &mut stage.grid.camera;
            match camera.style() {
                Style::Timeline => camera.timeline.show_whole(),
                Style::Map => camera.map.show_whole(),
                _ => {}
            }
        });
    }
}

/// The photo next to another one, as they're on screen.
pub fn beside(stage: &Stage, at: u32, step: Step) -> u32 {
    let way = match step {
        Step::Back => timeline::Way::Back,
        Step::On => timeline::Way::On,
        Step::Up => timeline::Way::Up,
        Step::Down => timeline::Way::Down,
    };
    let camera = &stage.grid.camera;
    match camera.style() {
        Style::Map => camera.map.beside(at, way),
        _ => camera.timeline.beside(at, way),
    }
}
