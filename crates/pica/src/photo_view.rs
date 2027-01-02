//! The interface around an open photo.

use crate::{
    crop::{REACH, handle_at},
    dialog::chip,
    drag::Drag,
    play::{Sign, sign},
    settings::Setting,
    stage::{PANEL as PANEL_WIDTH, STRIP, TOOLBAR},
    viewer::Compare,
    window::{ACCENT, BORDER, PANEL, Pica, SECONDARY, button, overlay},
};
use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, CursorStyle, Div, FontWeight,
    IntoElement, MouseButton, MouseDownEvent, PinchEvent, Pixels, ScrollDelta, ScrollEvent,
    Stateful, TouchPhase, Window, canvas, div, fill, outline, point, prelude::*, px, quad, rgb,
    rgba, size,
};
use pica_grid::{Area, Touch};
use pica_library::Stack;
use std::time::{Duration, Instant};

/// Something about the open photo that can be clicked, in its corner.
pub fn mark(id: &'static str, on: bool) -> Stateful<Div> {
    let lit = if on { rgb(0x2a97ff) } else { rgba(0x000000e0) };
    tag(id, on).hover(move |s| s.bg(lit))
}

/// The same if it can only be read.
pub fn tag(id: &'static str, on: bool) -> Stateful<Div> {
    let (color, edge) = match on {
        true => (rgb(ACCENT), rgb(ACCENT)),
        false => (rgba(0x000000b0), rgba(0xffffff30)),
    };
    div()
        .id(id)
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded_full()
        .border_1()
        .border_color(edge)
        .bg(color)
        .occlude()
}

/// How far to swipe for the next photo, in points.
const SWIPE: f32 = 60.0;
/// How far a scroll goes until its direction is clear, in points.
const CLEAR: f32 = 4.0;
/// Seconds without a movement that end a gesture.
const PAUSE: f32 = 0.3;
/// How much closer a scroll by a point goes.
const ZOOM: f64 = 0.006;
/// How far the mouse can move and still be in the same place, in points.
const STILL: f64 = 3.0;
/// How far to scroll for each photo, over an open one and over the strip below.
const THROUGH: f32 = 60.0;
const ALONG: f32 = 30.0;
/// Room for the window's own buttons.
const BUTTONS: f32 = 78.0;

/// Which way a scroll goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Across,
    UpDown,
}

/// A gesture on a touchpad so far.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gesture {
    way: Option<Way>,
    /// Across, and up or down, whichever way.
    moved: (f32, f32),
    last: Option<Instant>,
    swiped: f32,
    /// This one has done its work.
    done: bool,
    /// Pinching a whole photo even smaller closes it.
    squeezed: f32,
    /// It hasn't been anywhere before.
    fresh: bool,
    /// Where the last one was, which outlives it.
    place: Option<Place>,
}

/// Where a scroll is.
#[derive(Clone, Copy, Debug)]
struct Place {
    at: gpui::Point<Pixels>,
    photo: Option<u32>,
    /// It's not on the photo.
    beside: bool,
}

impl Gesture {
    /// Goes on with a scroll, and says which way it goes. That stays the same until
    /// the fingers are lifted, because they never move quite straight. The movement
    /// goes on by itself after that, and still belongs to the gesture.
    pub fn scroll(&mut self, x: f32, y: f32, starts: bool, now: Instant) -> Option<Way> {
        let went_on = |last: Instant| (now - last).as_secs_f32() < PAUSE;
        self.fresh = starts || !self.last.is_some_and(went_on);
        if self.fresh {
            *self = Self {
                fresh: true,
                place: self.place,
                ..Self::default()
            };
        }
        self.last = Some(now);
        self.moved = (self.moved.0 + x.abs(), self.moved.1 + y.abs());
        let (across, down) = self.moved;
        if self.way.is_none() && across + down >= CLEAR {
            self.way = Some(match across > down {
                true => Way::Across,
                false => Way::UpDown,
            });
        }
        self.way
    }

    /// Whether it's the moment to go to another photo, and which way.
    fn swipe(&mut self, x: f32) -> Option<i64> {
        self.swiped += x;
        if self.done || self.swiped.abs() <= SWIPE {
            return None;
        }
        self.done = true;
        Some(if self.swiped < 0.0 { 1 } else { -1 })
    }

    /// How many photos further a scroll leads, with one for each `step`. What's left
    /// counts for the next one. Each notch of a wheel is at least one photo.
    fn through(&mut self, by: f32, step: f32, notch: bool) -> i64 {
        self.swiped += by;
        let mut photos = (self.swiped / step).trunc();
        self.swiped -= photos * step;
        if notch && by != 0.0 {
            self.swiped = 0.0;
            photos = if photos == 0.0 { by.signum() } else { photos };
        }
        -photos as i64
    }
}

impl Pica {
    /// Everything around the photo, given how far it's opened.
    pub fn photo_view(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (opened, panel, film, cropping) = {
            let stage = self.stage.borrow();
            let viewer = stage.viewer.as_ref();
            (
                stage.opened(),
                stage.panel.value(),
                stage.film(),
                viewer.is_some_and(|v| !v.cropping.is_off()),
            )
        };
        div()
            .absolute()
            .size_full()
            .opacity(opened)
            .occlude()
            .child(self.photo_area((panel, film), cx))
            .children(self.video_view((panel, film), cx))
            .child(
                div()
                    .absolute()
                    .left(px(28.0))
                    .right(px(panel * PANEL_WIDTH + 28.0))
                    .top(px(TOOLBAR + 37.0))
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .children(self.around_marks(cx))
                    .children(self.upscale_mark(cx))
                    .children(self.live_mark(cx))
                    .children(self.stack_mark(cx))
                    .children(self.why_mark(cx)),
            )
            .when(cropping, |view| view.child(self.crop_overlay(window)))
            .children(self.map(cx))
            .children(self.split_line())
            .children(self.table_marks())
            .when(film > 0.0, |view| view.child(self.strip((panel, film), cx)))
            .when(panel > 0.0, |view| view.child(self.panel(panel, cx)))
            .when(self.editing.crop.is_some(), |view| {
                view.child(self.crop_bar((panel, film), cx))
            })
            .children(self.saying().map(|words| {
                // Above what controls a video.
                let above = if self.video().is_some() { 44.0 } else { 0.0 };
                div()
                    .absolute()
                    .left_0()
                    .right(px(panel * PANEL_WIDTH))
                    .bottom(px(film * STRIP + above))
                    .child(words)
            }))
            .child(
                div()
                    .absolute()
                    .right(px(panel * PANEL_WIDTH))
                    // There's no bar at the bottom here.
                    .bottom(px(film * STRIP - 40.0))
                    .children(self.info(cx)),
            )
            .child(self.photo_toolbar(cx))
    }

    /// Says that there are similar shots of the photo, and shows them or leaves them out.
    fn stack_mark(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.editing.crop.is_some() || self.is_comparing() {
            return None;
        }
        let (count, open) = match self.stack_at(self.current()?) {
            Stack::No => return None,
            Stack::Folded(count) => (count, false),
            Stack::Unfolded(count) | Stack::Follows(count) => (count, true),
        };
        let does = if open { "Fold" } else { "Unfold" };
        let mark = mark("similar shots", open)
            .flex_none()
            .child(format!("{count} similar shots"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(does))
            .child(div().opacity(0.6).child("S"))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_this_stack(cx)));
        Some(mark)
    }

    fn photo_area(&self, (panel, film): (f32, f32), cx: &mut Context<Self>) -> impl IntoElement {
        let trouble = {
            let stage = &mut *self.stage.borrow_mut();
            let photo = stage.viewer.as_ref().map(|viewer| viewer.photo);
            let failure = photo.and_then(|photo| stage.pictures.failure(photo));
            failure.map(|why| format!("This photo can't be opened: {why}"))
        };
        div()
            .absolute()
            .left_0()
            .top(px(TOOLBAR))
            .right(px(panel * PANEL_WIDTH))
            .bottom(px(film * STRIP))
            .flex()
            .items_center()
            .justify_center()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.scroll_photo(event, Some(event.position), cx);
            }))
            .on_pinch(cx.listener(Self::pinch_photo))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_photo))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.ask_home(cx)),
            )
            .when(self.editing.crop.is_some(), |area| {
                // The cursor depends on what's under it.
                area.on_mouse_move(cx.listener(|_, _, _, cx| cx.notify()))
            })
            .when(self.is_around(), |area| area.cursor(CursorStyle::OpenHand))
            .when(self.blurring.choosing, |area| {
                area.cursor(CursorStyle::Crosshair)
            })
            .when(self.video().is_some(), |area| {
                area.on_mouse_move(cx.listener(|this, event, _, cx| this.point_at_video(event, cx)))
            })
            .children(trouble.map(|words| div().text_color(rgb(SECONDARY)).child(words)))
    }

    fn press_photo(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.finish_typing(true, cx);
        if self.editing.crop.is_some() {
            let Some((_, rect)) = self.crop_on_screen() else {
                return;
            };
            let (at, scale) = {
                let stage = self.stage.borrow();
                (stage.pixels(event.position), stage.room.scale)
            };
            let drag = match handle_at(rect, at, REACH * scale) {
                Some(handle) => Drag::Crop {
                    handle,
                    from: rect,
                    start: event.position,
                },
                None => Drag::Turn {
                    angle: self.editing.now.frame.angle,
                    start: event.position,
                },
            };
            self.start_drag(drag, event.position, cx);
            return;
        }
        if self.blurring.choosing {
            self.start_drag(Drag::Focus, event.position, cx);
            return;
        }
        if self.is_around() && event.click_count < 2 {
            let drag = match event.modifiers.alt {
                true => Drag::Level(event.position),
                false => Drag::Around(event.position),
            };
            self.start_drag(drag, event.position, cx);
            return;
        }
        if event.click_count < 2 {
            self.click_table(event.position, cx);
        }
        if event.click_count == 2 {
            self.zoom_photo(Some(event.position), cx);
            return;
        }
        let near_line = self.line_on_screen().is_some_and(|x| {
            let away = f32::from(event.position.x - x);
            away.abs() < 10.0
        });
        let drag = match near_line {
            true => Drag::Split,
            false => Drag::Pan(event.position),
        };
        self.start_drag(drag, event.position, cx);
    }

    /// Goes from the whole photo to actual pixels, or back.
    pub fn zoom_photo(&mut self, at: Option<gpui::Point<Pixels>>, cx: &mut Context<Self>) {
        if self.with_gaze(cx, |gaze| gaze.toggle()) {
            return;
        }
        self.with_lens(cx, at, |lens, at| lens.toggle(at));
    }

    pub fn zoom_photo_by(&mut self, factor: f64, cx: &mut Context<Self>) {
        if self.with_gaze(cx, |gaze| gaze.zoom_to(factor)) {
            return;
        }
        self.with_lens(cx, None, |lens, at| {
            let to = lens.goal() * factor;
            lens.zoom_to(to, at);
        });
    }

    pub fn show_whole(&mut self, cx: &mut Context<Self>) {
        if self.with_gaze(cx, |gaze| gaze.land()) {
            return;
        }
        self.with_lens(cx, None, |lens, _| lens.show_whole());
    }

    /// Changes the zoom around a place in the window, or the middle.
    fn with_lens(
        &mut self,
        cx: &mut Context<Self>,
        at: Option<gpui::Point<Pixels>>,
        change: impl Fn(&mut pica_edit::Lens, (f64, f64)),
    ) {
        if self.editing.crop.is_some() {
            return;
        }
        self.with_stage(cx, |stage| {
            let (at, view) = (at.map(|at| stage.pixels(at)), stage.room.photo);
            if let Some(viewer) = &mut stage.viewer {
                viewer.look(at, view, change);
            }
        });
    }

    /// Moves what's seen of a photo, in points.
    pub fn move_photo(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let scale = self.stage.borrow().room.scale;
        let (x, y) = (x as f64 * scale, y as f64 * scale);
        self.with_lens(cx, None, |lens, _| lens.move_by(x, y));
    }

    /// Brings a place in the photo to the middle, where 1 is all of its width or
    /// height.
    pub fn center_photo(&mut self, x: f64, y: f64, cx: &mut Context<Self>) {
        self.with_lens(cx, None, |lens, _| lens.center_on(x, y));
    }

    /// Goes on with a scroll. Returns how far across and down it goes, and whether
    /// that's the notch of a wheel.
    fn scrolled(&mut self, event: &ScrollEvent) -> (f32, f32, bool) {
        let delta = event.delta.pixel_delta(px(24.0));
        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        let starts = event.touch_phase == TouchPhase::Started;
        self.gesture.scroll(x, y, starts, Instant::now());
        (x, y, matches!(event.delta, ScrollDelta::Lines(_)))
    }

    /// Goes to the photos that a scroll leads to.
    fn go_through(&mut self, by: f32, step: f32, notch: bool, cx: &mut Context<Self>) {
        let photos = self.gesture.through(by, step, notch);
        if photos != 0 {
            self.turn_page(photos, cx);
            let open = self.current();
            if let Some(place) = &mut self.gesture.place {
                place.photo = open;
            }
        }
    }

    /// Whether a scroll is beside the open photo. The next photo can have another
    /// shape, so that stays the same until the mouse moves: nobody wants to zoom
    /// all of a sudden on their way through photos.
    fn is_beside(&mut self, at: gpui::Point<Pixels>) -> bool {
        let photo = self.current();
        let same = |last: &Place| {
            let still = (last.at - at).magnitude() < STILL;
            !self.gesture.fresh || (still && last.photo == photo)
        };
        if let Some(last) = self.gesture.place.filter(same) {
            return last.beside;
        }
        let beside = {
            let stage = self.stage.borrow();
            let viewer = stage.viewer.as_ref();
            viewer.is_some_and(|v| !v.is_on(stage.pixels(at), stage.room.photo))
        };
        self.gesture.place = Some(Place { at, photo, beside });
        beside
    }

    /// Whether scrolling up and down over a photo goes to others. While they're
    /// edited or compared, it zooms.
    fn scrolls_through(&self) -> bool {
        let editing = self.stage.borrow().panel.is_on();
        !editing && !self.is_comparing() && self.has(Setting::ScrollThrough)
    }

    /// Up and down goes to other photos or zooms. Sideways goes to the next one. A
    /// photo that's only partly in view moves instead of leaving, and with shift, it
    /// always does. Beside the photo, any way goes to others.
    fn scroll_photo(
        &mut self,
        event: &ScrollEvent,
        at: Option<gpui::Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if self.editing.crop.is_some() {
            return;
        }
        let (x, y, notch) = self.scrolled(event);
        // A wheel has no way to be crooked.
        let way = match notch {
            true if x.abs() <= y.abs() => Some(Way::UpDown),
            _ => self.gesture.way,
        };
        let held = event.modifiers;
        let zooms = held.platform || held.control;
        if self.is_around() {
            if held.shift || (way == Some(Way::Across) && !zooms) {
                self.move_around(x, if held.shift { y } else { 0.0 }, cx);
            } else if zooms || way == Some(Way::UpDown) {
                let factor = (y as f64 * ZOOM).exp();
                self.with_gaze(cx, |gaze| match notch {
                    true => gaze.zoom_to(factor),
                    false => gaze.zoom_by(factor),
                });
            }
            return;
        }
        let through = !zooms && self.scrolls_through();
        let beside = at.is_some_and(|at| self.is_beside(at));
        if beside && !zooms && !held.shift {
            self.go_through(x + y, THROUGH, notch, cx);
        } else if held.shift || (through && !self.is_whole()) {
            self.move_photo(x, y, cx);
        } else if through && way == Some(Way::UpDown) {
            self.go_through(y, THROUGH, notch, cx);
        } else if zooms || way == Some(Way::UpDown) {
            let factor = (y as f64 * ZOOM).exp();
            self.with_lens(cx, at, |lens, at| match notch {
                // A wheel goes in steps, and this makes them smooth.
                true => lens.zoom_to(lens.goal() * factor, at),
                false => lens.zoom_by(factor, at),
            });
        } else if way == Some(Way::Across) {
            if !self.is_whole() {
                self.move_photo(x, y, cx);
            } else if let Some(by) = self.gesture.swipe(x) {
                self.turn_page(by, cx);
            }
        }
    }

    fn is_whole(&self) -> bool {
        let stage = self.stage.borrow();
        stage.viewer.as_ref().is_none_or(|v| v.lens().is_whole())
    }

    fn pinch_photo(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let factor = (1.0 + event.delta as f64).max(0.1);
        if self.with_gaze(cx, |gaze| gaze.zoom_by(factor)) {
            return;
        }
        if self.is_whole() && event.delta < 0.0 {
            self.gesture.squeezed -= event.delta;
        } else {
            self.gesture.squeezed = 0.0;
            self.with_lens(cx, Some(event.position), |lens, at| {
                lens.zoom_by(factor, at);
            });
        }
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            let close = self.gesture.squeezed > 0.18 && self.editing.crop.is_none();
            self.gesture = Gesture::default();
            if close {
                self.close_photo(cx);
            }
        }
    }

    fn photo_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self
            .current()
            .filter(|photo| self.stage.borrow().pictures.is_loading(*photo));
        let (panel, compare, zoom, table, width) = {
            let stage = self.stage.borrow();
            let viewer = stage.viewer.as_ref();
            (
                stage.panel.is_on(),
                viewer.map_or(Compare::No, |v| v.compare),
                viewer.map_or(String::new(), |v| match v.looking() {
                    Some(around) => format!("{:.0}°", around.gaze.angle()),
                    None => format!("{:.0}%", v.lens().scale() * 100.0),
                }),
                viewer.is_some_and(|v| v.table.is_some()),
                stage.room.size.0 as f64 / stage.room.scale,
            )
        };
        let details = self
            .details
            .as_ref()
            .filter(|d| Some(d.0) == self.current());
        let about = match details {
            Some((_, photo)) => self.about_photo(photo, cx),
            None => div().flex_1(),
        };
        let cropping = self.editing.crop.is_some();
        // What was upscaled can be compared with what it was before, too.
        let edited = !self.editing.now.is_default() || self.has_other_pixels();
        let video = self.video().is_some();
        // In a small window, what's needed least makes room for the rest.
        let narrow = width < 1200.0 && edited && !cropping && !table;
        let corner = self.corner(cx);
        self.as_title(div(), cx)
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TOOLBAR))
            .pl(px(if corner.is_none() { BUTTONS } else { 8.0 }))
            .pr(px(14.0))
            .flex()
            .items_center()
            .gap_2()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .occlude()
            .children(corner)
            .child(
                button("back", "‹ Photos")
                    .on_click(cx.listener(|this, _, _, cx| this.close_photo(cx))),
            )
            .child(about.pl_2())
            .children(loading.map(|photo| {
                // Most are here before anyone could read this.
                div()
                    .text_color(rgb(SECONDARY))
                    .child("Loading…")
                    .with_animation(
                        ("loading", photo),
                        Animation::new(Duration::from_millis(900)),
                        |words, part| words.opacity((part * 3.0 - 2.0).max(0.0)),
                    )
            }))
            .when(!cropping, |bar| {
                bar.child(self.judge_bar(self.current(), cx))
            })
            .child(
                div()
                    .id("zoom")
                    .w(px(44.0))
                    .text_color(rgb(SECONDARY))
                    .hover(|s| s.text_color(rgb(0xffffff)))
                    .child(zoom)
                    .on_click(cx.listener(|this, _, _, cx| this.zoom_photo(None, cx))),
            )
            .when(!cropping, |bar| {
                bar.child(
                    sign("play-photo", Sign::Play)
                        .on_click(cx.listener(|this, _, _, cx| this.play(cx))),
                )
                .child(
                    chip("compare", "Compare", table)
                        .on_click(cx.listener(|this, _, _, cx| this.compare_photos(cx))),
                )
                .when(!narrow, |bar| {
                    bar.child(self.tray_button(cx)).child(
                        button("collage", "Collage…")
                            .on_click(cx.listener(|this, _, _, cx| this.make_collage(cx))),
                    )
                })
            })
            .when(edited && !cropping && !table, |bar| {
                let split = matches!(compare, Compare::Split(_));
                bar.child(
                    chip("original", "Original", compare == Compare::Original).on_click(
                        cx.listener(|this, _, _, cx| this.compare(Compare::Original, cx)),
                    ),
                )
                .child(
                    chip("split", "Split", split).on_click(
                        cx.listener(|this, _, _, cx| this.compare(Compare::Split(0.5), cx)),
                    ),
                )
                .when(!narrow, |bar| {
                    bar.child(
                        chip("beside", "Side by Side", compare == Compare::SideBySide).on_click(
                            cx.listener(|this, _, _, cx| this.compare(Compare::SideBySide, cx)),
                        ),
                    )
                })
                .child(div().w(px(1.0)).h(px(16.0)).bg(rgb(BORDER)))
            })
            // The panel has one, too.
            .when(!panel && !cropping && !table, |bar| {
                bar.child(
                    self.auto_button(cx)
                        .when(video, |button| button.opacity(0.4)),
                )
            })
            .child(
                button("turn", "↻")
                    .when(video, |button| button.opacity(0.4))
                    .text_size(px(15.0))
                    .on_click(cx.listener(|this, _, _, cx| this.rotate(true, cx))),
            )
            .child(
                chip("crop", "Crop", cropping)
                    .when(video, |button| button.opacity(0.4))
                    .on_click(cx.listener(|this, _, _, cx| this.start_cropping(cx))),
            )
            .child(
                button("export", "Export…")
                    .on_click(cx.listener(|this, _, _, cx| this.ask_export(cx))),
            )
            .child(
                chip("edit", "Edit", panel)
                    .when(video, |button| button.opacity(0.4))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(cx))),
            )
    }

    /// All of the photo, small, with a frame around what's seen of it. The photo
    /// itself is drawn below.
    fn map(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (map, seen) = {
            let stage = self.stage.borrow();
            let (map, seen) = stage.viewer.as_ref()?.map(&stage.room)?;
            (
                points(map, stage.room.scale),
                points(seen, stage.room.scale),
            )
        };
        let frame = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                for outside in around(map, seen) {
                    window.paint_quad(fill(outside, rgba(0x00000066)));
                }
                window.paint_quad(outline(map, rgb(BORDER), Default::default()));
                window.paint_quad(outline(seen, rgb(0xffffff), Default::default()));
            },
        );
        Some(
            div()
                .absolute()
                .left(map.left())
                .top(map.top())
                .w(map.size.width)
                .h(map.size.height)
                .occlude()
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, cx.listener(Self::press_overview))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    this.scroll_photo(event, None, cx);
                }))
                .child(frame.absolute().size_full()),
        )
    }

    /// Takes hold of the frame, or brings it here first.
    fn press_overview(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let held = {
            let stage = self.stage.borrow();
            let map = stage.viewer.as_ref().and_then(|v| v.map(&stage.room));
            map.map(|(_, seen)| (stage.pixels(event.position), seen))
        };
        let Some(((x, y), seen)) = held else { return };
        let (middle, inside) = (seen.middle(), seen.contains(x, y));
        let drag = match inside {
            true => Drag::Map(middle.0 - x, middle.1 - y),
            false => Drag::Map(0.0, 0.0),
        };
        self.start_drag(drag, event.position, cx);
    }

    /// Where the line of a split comparison is, in points.
    fn line_on_screen(&self) -> Option<Pixels> {
        let stage = self.stage.borrow();
        let Compare::Split(part) = stage.viewer.as_ref()?.compare else {
            return None;
        };
        let (room, view) = (&stage.room, stage.room.photo);
        Some(px(((view.x + view.width * part) / room.scale) as f32))
    }

    fn split_line(&self) -> Option<impl IntoElement> {
        let x = self.line_on_screen()?;
        let now = match self.editing.now.is_default() && self.has_other_pixels() {
            true => "Upscaled",
            false => "Edited",
        };
        let label = |words: &'static str| {
            overlay()
                .top(px(TOOLBAR + 10.0))
                .px(px(7.0))
                .py(px(2.0))
                .text_size(px(11.0))
                .whitespace_nowrap()
                .child(words)
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .child(
                    div()
                        .absolute()
                        .left(x - px(0.5))
                        .top(px(TOOLBAR))
                        .w(px(1.0))
                        .h(px(4000.0))
                        .bg(rgba(0xffffffb0)),
                )
                .child(label("Original").left(x - px(72.0)))
                .child(label(now).left(x + px(12.0))),
        )
    }

    /// The crop, with everything outside of it darker.
    fn crop_overlay(&self, window: &Window) -> AnyElement {
        let Some((_, rect)) = self.crop_on_screen() else {
            return div().into_any_element();
        };
        let (room, part) = {
            let stage = self.stage.borrow();
            let viewer = stage.viewer.as_ref();
            (
                stage.room,
                viewer.map_or(0.0, |viewer| viewer.cropping.value()),
            )
        };
        let view = points(room.photo, room.scale);
        let crop = points(rect, room.scale);
        let mouse = window.mouse_position();
        let on = matches!(self.drag, Some(Drag::Crop { .. } | Drag::Turn { .. }));
        let hover = (!on && view.contains(&mouse)).then(|| {
            let at = self.stage.borrow().pixels(mouse);
            cursor(handle_at(rect, at, REACH * room.scale))
        });
        let turning = matches!(
            self.drag,
            Some(Drag::Turn { .. } | Drag::Slide(crate::editing::Control::Angle, _))
        );
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.with_content_mask(Some(gpui::ContentMask { bounds: view }), |window| {
                    paint_crop(view, crop, part, turning, window);
                });
                if let Some(cursor) = hover.filter(|_| part == 1.0) {
                    window.set_window_cursor_style(cursor);
                }
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// Shapes and straightening, below the photo being cropped.
    fn crop_bar(&self, (panel, film): (f32, f32), cx: &mut Context<Self>) -> impl IntoElement {
        let shape = self.editing.crop.and_then(|crop| crop.shape);
        let whole = self.full_size().map(|size| {
            let (width, height) = self.editing.now.frame.turned(size);
            width / height
        });
        let whole = whole.unwrap_or(1.5);
        let upright = shape.unwrap_or(whole) < 1.0;
        let shapes = [
            ("Free", None),
            ("Original", Some(whole)),
            ("1:1", Some(1.0)),
            ("3:2", Some(3.0 / 2.0)),
            ("4:3", Some(4.0 / 3.0)),
            ("5:4", Some(5.0 / 4.0)),
            ("16:9", Some(16.0 / 9.0)),
        ];
        let chips = shapes.into_iter().map(|(label, to)| {
            let to = match to {
                Some(to) if upright && label.contains(':') => Some(1.0 / to),
                to => to,
            };
            let same = match (shape, to) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-3,
                (a, b) => a.is_none() && b.is_none(),
            };
            chip(label, label, same).on_click(cx.listener(move |this, _, _, cx| {
                this.crop_to(to, cx);
            }))
        });
        div()
            .absolute()
            .left_0()
            .right(px(panel * PANEL_WIDTH))
            .bottom(px(film * STRIP + 10.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .px(px(12.0))
                    .py(px(7.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded_lg()
                    .bg(rgba(0x242424f0))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .occlude()
                    .children(chips)
                    .child(button("swap", "⇄").on_click(cx.listener(|this, _, _, cx| {
                        this.swap_shape(cx);
                    })))
                    .child(div().w(px(210.0)).mx(px(10.0)).child(self.angle_slider(cx)))
                    .child(
                        button("cancel", "Cancel").on_click(
                            cx.listener(|this, _, _, cx| this.finish_cropping(false, cx)),
                        ),
                    )
                    .child(
                        button("done", "Done")
                            .bg(rgb(ACCENT))
                            .hover(|s| s.bg(rgb(0x3399ff)))
                            .on_click(cx.listener(|this, _, _, cx| this.finish_cropping(true, cx))),
                    ),
            )
    }

    /// From landscape to portrait, or back.
    pub fn swap_shape(&mut self, cx: &mut Context<Self>) {
        let Some(size) = self.full_size().filter(|_| self.editing.crop.is_some()) else {
            return;
        };
        let (width, height) = self.editing.now.frame.size(size);
        self.crop_to(Some(height as f32 / width as f32), cx);
    }

    /// Photos before and after this one. The grid's thumbnails are drawn below.
    fn strip(&self, (panel, film): (f32, f32), cx: &mut Context<Self>) -> impl IntoElement {
        let stage = self.stage.borrow();
        let (scale, strip) = (stage.room.scale, stage.strip());
        let (canvas, layout) = (strip.canvas(), strip.layout());
        let current = stage.position().map(|position| {
            let place = layout.place_of(position);
            let place = Area {
                x: canvas.x + place.x,
                y: canvas.y + place.y,
                ..place
            };
            around_it(points(place, scale).dilate(px(2.0)))
                .rounded_sm()
                .border_2()
                .border_color(rgb(0xffffff))
        });
        let part = |part: Div| {
            part.occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::click_strip))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    let (x, y, notch) = this.scrolled(event);
                    this.go_through(x + y, ALONG, notch, cx);
                }))
        };
        let row = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px((film - 1.0) * STRIP))
            .h(px(STRIP))
            .border_t_1()
            .border_color(rgb(BORDER));
        // The shots of an unfolded stack, which rise from it.
        let tower = strip.tower().map(|tower| {
            let edge = points(tower, scale).dilate(px(5.0));
            part(around_it(edge))
        });
        div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .right(px(panel * PANEL_WIDTH))
            .overflow_hidden()
            .children(tower)
            .child(part(row))
            .children(current)
    }

    fn click_strip(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (hit, touched) = {
            let stage = self.stage.borrow();
            let ((x, y), strip) = (stage.pixels(event.position), stage.strip());
            let canvas = strip.canvas();
            let touched = stage.grid.touched(x - canvas.x, y - canvas.y);
            (
                strip.hit(x, y),
                // Until the photo has come all the way, it's the grid that was drawn last.
                touched.filter(|_| stage.opened() == 1.0),
            )
        };
        let Some(at) = hit else { return };
        if let Some(Touch::Stack(photo)) = touched {
            return self.click_stack(photo, cx);
        }
        let (shift, toggle) = (event.modifiers.shift, event.modifiers.secondary(cx));
        if shift || toggle {
            self.with_stage(cx, |stage| crate::window::select(stage, at, shift, toggle));
            return;
        }
        let photo = self.stage.borrow().grid.photos()[at as usize];
        self.open_photo(photo, cx);
    }

    /// Shows the shots of a stack above its number in the strip, or folds it again.
    /// Only those of the open photo are there.
    fn click_stack(&mut self, photo: u32, cx: &mut Context<Self>) {
        let risen = self.stage.borrow().has_risen(photo);
        if !risen {
            self.open_photo(photo, cx);
        }
        if risen || !self.library.is_unfolded(photo) {
            self.toggle_stack(photo, cx);
        }
    }

    /// Goes to the shot above or below in the stack that has risen from the strip.
    pub fn climb(&mut self, up: bool, cx: &mut Context<Self>) {
        let next = {
            let stage = self.stage.borrow();
            let shots = stage.strip().risen();
            shots.zip(stage.position()).and_then(|(shots, at)| {
                let next = if up { at + 1 } else { at.checked_sub(1)? };
                shots
                    .contains(&next)
                    .then(|| stage.grid.photos()[next as usize])
            })
        };
        if let Some(photo) = next {
            self.open_photo(photo, cx);
        }
    }
}

/// Something with these edges in the window.
fn around_it(edges: Bounds<Pixels>) -> Div {
    div()
        .absolute()
        .left(edges.left())
        .top(edges.top())
        .w(edges.size.width)
        .h(edges.size.height)
}

fn cursor(handle: Option<(i8, i8)>) -> CursorStyle {
    match handle {
        None => CursorStyle::Crosshair,
        Some((0, 0)) => CursorStyle::OpenHand,
        Some((_, 0)) => CursorStyle::ResizeLeftRight,
        Some((0, _)) => CursorStyle::ResizeUpDown,
        Some((x, y)) if x == y => CursorStyle::ResizeUpLeftDownRight,
        Some(_) => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// An area in pixels, in points.
fn points(area: Area, scale: f64) -> Bounds<Pixels> {
    let [x, y, width, height] =
        [area.x, area.y, area.width, area.height].map(|v| px((v / scale) as f32));
    Bounds::new(point(x, y), size(width, height))
}

/// What's outside of a part.
fn around(all: Bounds<Pixels>, part: Bounds<Pixels>) -> impl Iterator<Item = Bounds<Pixels>> {
    let sides = [
        (all.left(), all.top(), all.right(), part.top()),
        (all.left(), part.bottom(), all.right(), all.bottom()),
        (all.left(), part.top(), part.left(), part.bottom()),
        (part.right(), part.top(), all.right(), part.bottom()),
    ];
    let sides = sides
        .into_iter()
        .filter(|(x, y, to_x, to_y)| to_x > x && to_y > y);
    sides.map(|(x, y, to_x, to_y)| Bounds::from_corners(point(x, y), point(to_x, to_y)))
}

fn paint_crop(
    view: Bounds<Pixels>,
    crop: Bounds<Pixels>,
    part: f32,
    turning: bool,
    window: &mut Window,
) {
    // Outside is hidden at first, like in the normal view.
    let shade = rgba(0x1a1a1a00 | (255.0 - 95.0 * part) as u32);
    let (left, right) = (crop.left(), crop.right());
    let (top, bottom) = (crop.top(), crop.bottom());
    for outside in around(view, crop) {
        window.paint_quad(fill(outside, shade));
    }
    let faint = rgba(0xffffff00 | (80.0 * part) as u32);
    // Thirds to compose with, or a finer grid to find the horizon.
    let parts = if turning { 9 } else { 3 };
    for i in 1..parts {
        let at = i as f32 / parts as f32;
        let x = left + crop.size.width * at;
        let y = top + crop.size.height * at;
        let down = Bounds::new(point(x, top), size(px(1.0), crop.size.height));
        let across = Bounds::new(point(left, y), size(crop.size.width, px(1.0)));
        window.paint_quad(fill(down, faint));
        window.paint_quad(fill(across, faint));
    }
    let strong = rgba(0xffffff00 | (230.0 * part) as u32);
    window.paint_quad(outline(crop, strong, Default::default()));
    let middle = crop.center();
    for (x, y) in [
        (left, top),
        (middle.x, top),
        (right, top),
        (left, middle.y),
        (right, middle.y),
        (left, bottom),
        (middle.x, bottom),
        (right, bottom),
    ] {
        let handle = Bounds::centered_at(point(x, y), size(px(9.0), px(9.0)));
        window.paint_quad(quad(
            handle,
            px(2.0),
            strong,
            px(0.0),
            strong,
            Default::default(),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_keeps_its_direction_until_the_next_one() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut gesture = Gesture::default();
        assert_eq!(gesture.scroll(0.0, 1.0, true, at(0)), None);
        assert_eq!(gesture.scroll(1.0, 4.0, false, at(8)), Some(Way::UpDown));
        // Going astray doesn't turn the page.
        assert_eq!(gesture.scroll(90.0, 1.0, false, at(16)), Some(Way::UpDown));
        assert_eq!(gesture.scroll(9.0, 1.0, true, at(24)), Some(Way::Across));
        // A wheel never says when it starts.
        assert_eq!(gesture.scroll(0.0, 24.0, false, at(900)), Some(Way::UpDown));
        assert!(gesture.fresh);
        gesture.scroll(0.0, 24.0, false, at(950));
        assert!(!gesture.fresh);
    }

    #[test]
    fn a_swipe_turns_one_page() {
        let mut gesture = Gesture::default();
        let now = Instant::now();
        gesture.scroll(-9.0, 0.0, true, now);
        let pages = (0..40).filter_map(|_| gesture.swipe(-9.0));
        assert_eq!(pages.collect::<Vec<_>>(), [1]);
        gesture.scroll(9.0, 0.0, true, now);
        assert_eq!(gesture.swipe(70.0), Some(-1));
    }

    #[test]
    fn a_long_scroll_goes_past_many_photos() {
        let mut gesture = Gesture::default();
        let mut through = |by, notch| gesture.through(by, 60.0, notch);
        let photos = (0..30).map(|_| through(-9.0, false));
        assert_eq!(photos.sum::<i64>(), 4);
        // What was left over belongs to the same scroll.
        assert_eq!((through(-29.0, false), through(-1.0, false)), (0, 1));
        // A slow wheel says little, and a fast one more.
        assert_eq!((through(2.4, true), through(-2.4, true)), (-1, 1));
        assert_eq!((through(-150.0, true), through(0.0, true)), (2, 0));
    }
}
