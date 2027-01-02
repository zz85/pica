//! Blur for what isn't in focus: getting to know how near everything in the open photo is,
//! and choosing what's in focus right on it.

use crate::{
    dialog::Dialog,
    text,
    window::{ACCENT, Pica, SECONDARY, button},
};
use gpui::{Context, Div, Pixels, Point, SharedString, Task, div, prelude::*, px, rgb};
use pica_edit::{Group, Scene, Slider};
use pica_library::{Model, Readiness};
use std::sync::Arc;

/// How much blur there is if somebody chooses what's in focus and there was none.
const SOME: f32 = 0.4;
/// Something is as near as this part of the photo around it, if somebody clicks there.
const AROUND: f64 = 0.02;

#[derive(Default)]
pub struct Blurring {
    /// Clicks on the photo say what's in focus.
    pub choosing: bool,
    /// Where that was, from 0 to 1 on the photo before any edit, if it isn't known yet how
    /// near that is.
    clicked: Option<(f64, f64)>,
    asking: Option<Task<()>>,
    /// Nobody can tell about this photo.
    unknown: Option<u32>,
}

impl Pica {
    /// Finds out how near everything in the open photo is, if something should be blurred.
    pub fn look_deeper(&mut self, cx: &mut Context<Self>) {
        let editing = &self.editing;
        let edit = editing.trying.as_ref().unwrap_or(&editing.now);
        let needed = edit.is_blurred() || self.blurring.choosing;
        let Some(photo) = self.current().filter(|_| needed) else {
            return;
        };
        let unknown = self.blurring.unknown == Some(photo);
        if unknown || self.blurring.asking.is_some() || !self.can_blur() {
            return;
        }
        let developer = {
            let stage = self.stage.borrow();
            if stage.pictures.scene(photo).is_some() {
                return;
            }
            stage.pictures.developer().clone()
        };
        let sound = self.library.sounder();
        let found = cx.background_spawn(async move {
            // That takes longer than a frame the first time.
            developer.warm_blur();
            sound(photo).ok().flatten()
        });
        self.blurring.asking = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.blurring.asking = None;
                match found {
                    Some(scene) => this.sound_photo(photo, scene, cx),
                    None => {
                        this.blurring.unknown = Some(photo);
                        this.say("Pica can't tell what's near in this photo", cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn sound_photo(&mut self, photo: u32, scene: Arc<Scene>, cx: &mut Context<Self>) {
        self.stage.borrow_mut().pictures.sound(photo, scene);
        if self.blurring.choosing {
            // There's more in it than while the model was missing.
            self.reveal_lens();
        }
        let clicked = self.blurring.clicked.take();
        if let Some(at) = clicked.filter(|_| self.current() == Some(photo)) {
            self.focus_at(photo, at, cx);
            if self.drag.is_none() {
                self.commit(cx);
            }
        }
    }

    fn can_blur(&self) -> bool {
        self.status.model(Model::Depth) == Readiness::Ready
    }

    /// Lets the user click on what's in focus, or doesn't anymore.
    pub fn choose_focus(&mut self, cx: &mut Context<Self>) {
        let photo = self.current();
        if photo.is_none() || !self.can_edit(&photo.into_iter().collect::<Vec<_>>(), cx) {
            return;
        }
        if self.is_around() {
            return self.say("There's no blur while you look around", cx);
        }
        if !self.stage.borrow().panel.is_on() {
            self.toggle_panel(cx);
        }
        if !self.editing.open.contains(&Group::Lens) {
            self.editing.open.push(Group::Lens);
        }
        self.reveal_lens();
        if self.blurring.choosing {
            self.stop_choosing_focus();
        } else if self.status.model(Model::Depth) == Readiness::Missing {
            self.dialog = Some(Dialog::Model(Model::Depth));
        } else {
            self.begin_choosing_focus(cx);
        }
        cx.notify();
    }

    /// The same, also if the model isn't there yet.
    pub fn begin_choosing_focus(&mut self, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.blurring.choosing = true;
            self.say("Click what should be in focus", cx);
        }
    }

    /// Scrolls the panel to its section.
    fn reveal_lens(&self) {
        if let Some(place) = Group::ALL.iter().position(|group| *group == Group::Lens) {
            self.editing.sections.scroll_to_item(place);
        }
    }

    pub fn stop_choosing_focus(&mut self) {
        (self.blurring.choosing, self.blurring.clicked) = (false, None);
    }

    /// Puts what's at a place in the window in focus, if that's on the photo.
    pub fn focus_on(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(photo) = self.current() else {
            return;
        };
        let place = {
            let stage = &mut *self.stage.borrow_mut();
            let (at, view) = (stage.pixels(at), stage.room.photo);
            let place = stage.viewer.as_ref().and_then(|v| v.place_at(at, view));
            let full = stage.pictures.get(photo).map(|picture| picture.full);
            place.zip(full)
        };
        let Some(((x, y), full)) = place else {
            return;
        };
        let original = self.editing.now.frame.to_original(full);
        let (x, y) = original.apply(x as f32, y as f32);
        self.focus_at(photo, (x.into(), y.into()), cx);
    }

    /// The same for a place on the photo before any edit.
    fn focus_at(&mut self, photo: u32, (x, y): (f64, f64), cx: &mut Context<Self>) {
        let scene = self.stage.borrow().pictures.scene(photo).cloned();
        let Some(scene) = scene else {
            self.blurring.clicked = Some((x, y));
            if !self.can_blur() {
                self.say("It gets blurred as soon as the model is there", cx);
            }
            return;
        };
        let area = (x - AROUND / 2.0, y - AROUND / 2.0, AROUND, AROUND);
        let focus = scene.slider(scene.depth.within(area, 0.5));
        self.change(cx, |edit| {
            edit.adjust.set(Slider::FOCUS, focus);
            if !edit.is_blurred() {
                edit.adjust.set(Slider::BLUR, SOME);
            }
        });
    }

    /// What's in its section of the panel.
    pub fn lens(&self, cx: &mut Context<Self>) -> Div {
        let words = |words: String| {
            div()
                .text_size(px(11.0))
                .text_color(rgb(SECONDARY))
                .child(SharedString::from(words))
        };
        let content = div().flex().flex_col().gap(px(8.0));
        let model = Model::Depth;
        match self.status.model(model) {
            Readiness::Missing => content
                .child(words(
                    "Blurs what isn't in focus, as a large lens would.".into(),
                ))
                .child(
                    button(
                        "get depth",
                        format!("Download {}…", text::bytes(model.size())),
                    )
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.choose_focus(cx);
                    })),
                ),
            Readiness::Coming(bytes) => {
                let percent = bytes * 100 / model.size();
                content.child(words(format!("Getting {}: {percent}%", model.name())))
            }
            Readiness::Ready => {
                let choosing = self.blurring.choosing;
                let label = match choosing {
                    true => "Done",
                    false => "Choose What's in Focus",
                };
                content
                    .child(self.sliders(Slider::in_group(Group::Lens), cx))
                    .child(
                        button("choose focus", label)
                            .justify_center()
                            .when(choosing, |button| button.bg(rgb(ACCENT)))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_focus(cx))),
                    )
            }
        }
    }
}
