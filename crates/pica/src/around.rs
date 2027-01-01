//! Looking around in a photo that has everything around the camera.

use crate::{
    drag::Drag,
    motion::Glide,
    photo_view::mark,
    pictures::Pictures,
    stage::Room,
    viewer::{Compare, Viewer},
    window::Pica,
};
use gpui::{Context, FontWeight, IntoElement, Pixels, Point, div, prelude::*, px};
use pica_edit::{Gaze, Globe};
use pica_grid::Area;

pub struct Around {
    pub photo: u32,
    /// Stays the same when more of the photo has been loaded, or the view would jump.
    pub globe: Globe,
    pub gaze: Gaze,
    /// From the photo as it is to what's seen from inside of it.
    pub opened: Glide,
    /// Pixels from the middle of the view to its nearest edge.
    nearest: f64,
}

impl Around {
    /// Whether nothing is left of the photo as it is.
    pub fn is_all(&self) -> bool {
        self.opened.value() == 1.0
    }

    /// Screen pixels per photo pixel in the middle, if the photo is that wide.
    pub fn scale(&self, width: f64) -> f64 {
        self.nearest / self.gaze.reach() as f64 * std::f64::consts::TAU / width
    }
}

fn nearest(view: Area) -> f64 {
    (view.width.min(view.height) / 2.0).max(1.0)
}

/// How far the mouse went around the middle, clockwise.
fn angle(view: Area, from: (f64, f64), to: (f64, f64)) -> f32 {
    let (x, y) = view.middle();
    let direction = |at: (f64, f64)| (at.1 - y).atan2(at.0 - x);
    let by = direction(to) - direction(from);
    (by - (by / std::f64::consts::TAU).round() * std::f64::consts::TAU) as f32
}

impl Viewer {
    /// What there is to look around in.
    pub fn globe(&self, pictures: &mut Pictures) -> Option<Globe> {
        let free = self.table.is_none() && !self.cropping.is_on();
        pictures.get(self.photo).filter(|_| free)?.original.globe
    }

    /// Who looks around, unless that's just ending.
    pub fn looking(&self) -> Option<&Around> {
        let around = self.around.as_ref();
        around.filter(|around| around.opened.is_on())
    }

    fn enter_around(&mut self, globe: Globe, gaze: Gaze) {
        let mut opened = Glide::new(0.25);
        opened.go(true);
        self.compare = Compare::No;
        self.around = Some(Around {
            photo: self.photo,
            globe,
            gaze,
            opened,
            nearest: 1.0,
        });
    }

    pub fn leave_around(&mut self) {
        if let Some(around) = &mut self.around {
            around.opened.go(false);
        }
    }

    /// Moves on. Whoever goes to the next photo also looks around in that one.
    pub fn tick_around(&mut self, seconds: f64, pictures: &mut Pictures, room: &Room) -> bool {
        let both = matches!(self.compare, Compare::Split(_) | Compare::SideBySide);
        if self.table.is_some() || self.cropping.is_on() || both {
            self.leave_around();
        }
        let (photo, next) = (self.photo, pictures.get(self.photo));
        let Some(around) = &mut self.around else {
            return false;
        };
        if around.photo != photo
            && let Some(next) = next
        {
            let Some(globe) = next.original.globe.filter(|_| around.opened.is_on()) else {
                self.around = None;
                return false;
            };
            (around.photo, around.globe) = (photo, globe);
            around.gaze = match around.gaze.is_planet() {
                true => Gaze::planet(globe.kind),
                false => Gaze::at(globe.kind),
            };
        }
        around.nearest = nearest(room.photo);
        let busy = around.gaze.tick(seconds) | around.opened.tick(seconds);
        if around.opened.is_off() {
            self.around = None;
        }
        busy
    }
}

impl Pica {
    pub fn is_around(&self) -> bool {
        let stage = self.stage.borrow();
        let viewer = stage.viewer.as_ref();
        viewer.is_some_and(|viewer| viewer.looking().is_some())
    }

    /// Looks around in the open photo from where the camera was, or from so far above that
    /// it's a planet. Somebody who does that already goes back.
    pub fn look_around(&mut self, planet: bool, cx: &mut Context<Self>) {
        let found = {
            let stage = &mut *self.stage.borrow_mut();
            let Some(viewer) = &mut stage.viewer else {
                return;
            };
            let globe = viewer.globe(&mut stage.pictures);
            let is_on = viewer.looking().is_some();
            match (&mut viewer.around, globe) {
                (Some(around), _) if is_on => {
                    match (planet, around.gaze.is_planet()) {
                        (true, true) => around.gaze.land(),
                        (true, false) => around.gaze.rise(),
                        (false, _) => around.opened.go(false),
                    }
                    true
                }
                (_, Some(globe)) => {
                    let gaze = match planet {
                        true => Gaze::planet(globe.kind),
                        false => Gaze::at(globe.kind),
                    };
                    viewer.enter_around(globe, gaze);
                    true
                }
                (_, None) => false,
            }
        };
        if !found {
            self.say("This isn't a 360° photo", cx);
        }
        cx.notify();
    }

    pub fn leave_around(&mut self, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            if let Some(viewer) = &mut stage.viewer {
                viewer.leave_around();
            }
        });
    }

    /// Changes something while somebody looks around. Returns whether somebody does.
    fn change_around(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Around, Area),
    ) -> bool {
        let is_around = self.is_around();
        self.with_stage(cx, |stage| {
            let around = stage.viewer.as_mut().and_then(|v| v.around.as_mut());
            if let Some(around) = around.filter(|_| is_around) {
                change(around, stage.room.photo);
            }
        });
        is_around
    }

    pub fn with_gaze(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Gaze)) -> bool {
        self.change_around(cx, |around, _| change(&mut around.gaze))
    }

    /// Moves what's in view, in points.
    pub fn move_around(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let scale = self.stage.borrow().room.scale;
        self.change_around(cx, |around, view| {
            let part = |by: f32| (by as f64 * scale / nearest(view)) as f32;
            around.gaze.move_by(part(x), part(y));
        });
    }

    /// Follows the mouse: a planet turns, and anything else moves.
    pub fn drag_around(&mut self, from: Point<Pixels>, to: Point<Pixels>, cx: &mut Context<Self>) {
        let (start, end) = self.in_pixels(from, to);
        let mut moves = true;
        self.change_around(cx, |around, view| {
            if around.gaze.is_planet() {
                around.gaze.spin(angle(view, start, end));
                moves = false;
            }
        });
        if moves {
            let by = to - from;
            self.move_around(by.x.into(), by.y.into(), cx);
        }
    }

    /// Turns the world until it's level.
    pub fn level_around(&mut self, from: Point<Pixels>, to: Point<Pixels>, cx: &mut Context<Self>) {
        let (from, to) = self.in_pixels(from, to);
        self.change_around(cx, |around, view| {
            around.globe.roll(&around.gaze, angle(view, from, to));
        });
    }

    fn in_pixels(&self, from: Point<Pixels>, to: Point<Pixels>) -> ((f64, f64), (f64, f64)) {
        let stage = self.stage.borrow();
        (stage.pixels(from), stage.pixels(to))
    }

    /// Says that there's more to the photo, and shows it.
    pub fn around_marks(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let planet = {
            let stage = &mut *self.stage.borrow_mut();
            let viewer = stage.viewer.as_ref()?;
            viewer.globe(&mut stage.pictures)?;
            viewer.looking().map(|around| around.gaze.is_planet())
        };
        // While the mouse is held down, they'd only be in the way.
        let dragging = matches!(self.drag, Some(Drag::Around(_) | Drag::Level(_)));
        let one = |id, on, name: &'static str, key: &'static str| {
            mark(id, on)
                .flex_none()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().opacity(0.6).child(key))
        };
        let marks = div()
            .flex()
            .flex_none()
            .gap(px(8.0))
            .when(dragging, |marks| marks.opacity(0.4))
            .child(
                one("look around", planet == Some(false), "Look Around", "O").on_click(
                    cx.listener(move |this, _, _, cx| match planet {
                        Some(true) => this.look_around(true, cx),
                        _ => this.look_around(false, cx),
                    }),
                ),
            )
            .child(
                one("tiny planet", planet == Some(true), "Tiny Planet", "⇧O")
                    .on_click(cx.listener(|this, _, _, cx| this.look_around(true, cx))),
            );
        Some(marks)
    }
}
