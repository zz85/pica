//! Everything that's moved by holding a mouse button. While something is, it
//! follows the mouse anywhere, because hands don't stay inside of small things.

use crate::{
    collage::Dial,
    crop::{self, CropView, Handle},
    editing::Control,
    stage::Stage,
    timeline::Throw,
    viewer::Compare,
    window::Pica,
};
use gpui::{
    Bounds, Context, IntoElement, MouseMoveEvent, MouseUpEvent, Pixels, Point, canvas, prelude::*,
};
use pica_edit::{Channel, Crop};
use pica_grid::Area;

/// Dragging a point this far out of the curve's square removes it, in points.
const AWAY: f32 = 26.0;

#[derive(Clone, Copy, Debug)]
pub enum Drag {
    Years,
    /// The timeline, or the map.
    Throw(Throw),
    /// What's in view, on the overview of the timeline.
    Overview,
    /// Along a track from left to right.
    Slide(Control, Bounds<Pixels>),
    Curve {
        channel: Channel,
        point: usize,
        square: Bounds<Pixels>,
    },
    Crop {
        handle: Handle,
        from: Area,
        start: Point<Pixels>,
    },
    /// Straightening by dragging outside of the crop.
    Turn {
        angle: f32,
        start: Point<Pixels>,
    },
    Pan(Point<Pixels>),
    /// What's seen by somebody who looks around in a photo, or what's level there.
    Around(Point<Pixels>),
    Level(Point<Pixels>),
    /// What's seen of a photo, on its overview. Says how far the middle of that is
    /// from the mouse.
    Map(f64, f64),
    /// The line between the original and the edited photo.
    Split,
    /// Over a photo, to what should be in focus.
    Focus,
    /// Along a track that says how far a video is.
    Film(Bounds<Pixels>),
    /// A photo on a collage, from where the mouse was pressed.
    Piece(Point<Pixels>),
    /// The corner of one that turns it.
    Corner,
    /// Along a track that's for a collage.
    Dial(Dial, Bounds<Pixels>),
}

impl Pica {
    /// Listens to the whole window while something is being dragged.
    pub fn drag_listener(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.drag?;
        let moved = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            if event.dragging() {
                this.drag_to(event.position, cx);
            } else {
                this.drop_it(cx);
            }
        });
        let released = cx.listener(|this, _: &MouseUpEvent, _, cx| this.drop_it(cx));
        let listen = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.bubble() {
                        moved(event, window, cx);
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase.bubble() {
                        released(event, window, cx);
                    }
                });
            },
        );
        Some(listen.absolute())
    }

    pub fn start_drag(&mut self, drag: Drag, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.finish_typing(true, cx);
        self.drag = Some(drag);
        self.drag_to(at, cx);
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            None => {}
            Some(Drag::Years) => self.scrub(at.y, cx),
            Some(Drag::Throw(throw)) => self.pull(throw, at, cx),
            Some(Drag::Overview) => self.scrub_overview(at, cx),
            Some(Drag::Piece(start)) => self.drag_piece(start, at, cx),
            Some(Drag::Corner) => self.drag_corner(at, cx),
            Some(Drag::Dial(dial, track)) => self.slide_dial(dial, track, at, cx),
            Some(Drag::Slide(control, track)) => {
                let part = f32::from(at.x - track.left()) / f32::from(track.size.width).max(1.0);
                let (low, high) = control.range();
                let mut value = low + (high - low) * part.clamp(0.0, 1.0);
                // Zero is easy to find again.
                if low < 0.0 && value.abs() < (high - low) * 0.012 {
                    value = 0.0;
                }
                self.change(cx, |edit| control.set(edit, value));
            }
            Some(Drag::Curve {
                channel,
                point,
                square,
            }) => {
                let away = square.dilate(gpui::px(AWAY));
                let size = square.size;
                let x = f32::from(at.x - square.left()) / f32::from(size.width);
                let y = 1.0 - f32::from(at.y - square.top()) / f32::from(size.height);
                let start = self.dragged_curve.clone().unwrap_or_default();
                self.change(cx, |edit| {
                    let mut curve = start;
                    if away.contains(&at) {
                        curve.move_point(point, x, y);
                    } else {
                        curve.remove(point);
                    }
                    edit.adjust.set_curve(channel, curve);
                });
            }
            Some(Drag::Crop {
                handle,
                from,
                start,
            }) => {
                let (Some((view, _)), Some(size)) = (self.crop_on_screen(), self.full_size())
                else {
                    return;
                };
                let scale = self.stage.borrow().room.scale;
                let by = at - start;
                let by = (
                    f32::from(by.x) as f64 * scale,
                    f32::from(by.y) as f64 * scale,
                );
                let shape = self.editing.crop.and_then(|crop| crop.shape);
                let to = view.crop(crop::dragged(from, handle, by, shape.map(f64::from)));
                self.change(cx, |edit| {
                    let frame = &mut edit.frame;
                    frame.crop = frame.fitted(size);
                    if shape.is_none() || handle == (0, 0) {
                        // At an edge, it still slides along.
                        let now = frame.crop;
                        let across = Crop {
                            y: now.y,
                            height: now.height,
                            ..to
                        };
                        frame.crop_towards(across, size);
                    }
                    frame.crop_towards(to, size);
                });
            }
            Some(Drag::Turn { angle, start }) => {
                let Some((_, rect)) = self.crop_on_screen() else {
                    return;
                };
                let (x, y) = rect.middle();
                let direction = |at: Point<Pixels>| {
                    let (to_x, to_y) = self.stage.borrow().pixels(at);
                    (to_y - y).atan2(to_x - x).to_degrees() as f32
                };
                let mut by = direction(at) - direction(start);
                by -= (by / 360.0).round() * 360.0;
                self.change(cx, |edit| Control::Angle.set(edit, angle + by));
            }
            Some(Drag::Pan(last)) => {
                self.drag = Some(Drag::Pan(at));
                let by = at - last;
                self.move_photo(by.x.into(), by.y.into(), cx);
            }
            Some(Drag::Around(last)) => {
                self.drag = Some(Drag::Around(at));
                self.drag_around(last, at, cx);
            }
            Some(Drag::Level(last)) => {
                self.drag = Some(Drag::Level(at));
                self.level_around(last, at, cx);
            }
            Some(Drag::Map(x, y)) => {
                let (to, map) = {
                    let stage = self.stage.borrow();
                    let viewer = stage.viewer.as_ref();
                    (stage.pixels(at), viewer.and_then(|v| v.map(&stage.room)))
                };
                if let Some((map, _)) = map {
                    let to = (to.0 + x - map.x, to.1 + y - map.y);
                    self.center_photo(to.0 / map.width, to.1 / map.height, cx);
                }
            }
            Some(Drag::Film(track)) => self.scrub_video(track, at, cx),
            Some(Drag::Focus) => self.focus_on(at, cx),
            Some(Drag::Split) => self.with_stage(cx, |stage| {
                let (x, _) = stage.pixels(at);
                let view = stage.room.photo;
                if let Some(viewer) = &mut stage.viewer {
                    let part = (x - view.x) / view.width;
                    viewer.compare = Compare::Split(part.clamp(0.02, 0.98));
                }
            }),
        }
    }

    pub fn drop_it(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Throw(throw)) => self.let_go(throw, cx),
            Some(Drag::Piece(_)) => self.drop_piece(cx),
            Some(Drag::Corner) => self.drop_corner(cx),
            Some(Drag::Film(_)) => self.let_video_go(cx),
            _ => {}
        }
        self.dragged_curve = None;
        self.commit(cx);
        cx.notify();
    }

    /// The crop as it's on screen, in pixels.
    pub fn crop_on_screen(&self) -> Option<(CropView, Area)> {
        let Stage {
            viewer,
            pictures,
            room,
            ..
        } = &mut *self.stage.borrow_mut();
        viewer.as_ref()?.crop(pictures, room)
    }
}
