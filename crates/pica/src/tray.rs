//! The tray: photos from anywhere, put together for a collage, an album, an export or
//! a slideshow. It's below the photos for as long as there's something in it, and
//! still there after a restart.

use crate::{
    browse::{Arrival, Hop},
    editing::Step,
    play::{Sign, sign},
    previews::image,
    stage::SIDEBAR,
    text,
    window::{BORDER, HOVER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    AppContext as _, Context, Div, MouseButton, ObjectFit, RenderImage, Stateful, Task, div, img,
    prelude::*, px, rgb, rgba,
};
use pica_edit::Edit;
use pica_library::{EVERYTHING, Part, Show};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// In points.
const HEIGHT: f32 = 66.0;
const PICTURE: f32 = 50.0;
const GAP: f32 = 5.0;
/// What the words and buttons beside the pictures need.
const BUTTONS: f32 = 460.0;
/// The longest side of a picture, in pixels. There's more of a photo than what's seen.
const SIZE: u32 = 160;

#[derive(Default)]
pub struct Tray {
    /// In the order in which they came. Some can be hidden, or not there right now.
    photos: Vec<u32>,
    /// Those that can be seen.
    seen: Arc<[u32]>,
    pictures: HashMap<u32, Picture>,
    making: Option<Task<()>>,
}

/// A small picture of a photo, and what was done to it by then.
struct Picture {
    edit: Option<Arc<Edit>>,
    /// None if it can't be opened.
    image: Option<Arc<RenderImage>>,
}

impl Tray {
    /// Whether there's something to see in it.
    pub fn is_there(&self) -> bool {
        !self.seen.is_empty()
    }

    pub fn height(&self) -> f32 {
        if self.is_there() { HEIGHT } else { 0.0 }
    }

    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.making.is_some()
    }
}

impl Pica {
    /// Whether all of some photos are in it. Not if there are none.
    fn is_in_tray(&self, photos: &[u32]) -> bool {
        let is_in = |photo: &u32| self.tray.seen.contains(photo);
        !photos.is_empty() && photos.iter().all(is_in)
    }

    /// Whether the tray is what the grid shows.
    fn is_tray_shown(&self) -> bool {
        matches!(self.library.shown().1, Part::Tray(_))
    }

    /// Finds out what's in it, and whether that can be seen.
    pub fn look_into_tray(&mut self) {
        self.tray.photos = self.library.tray();
        let seen = self.library.in_sight(&self.tray.photos);
        if *seen != *self.tray.seen {
            self.tray.seen = seen.into();
            self.follow_tray();
        }
    }

    /// Shows the same photos in the grid, if that shows the tray.
    fn follow_tray(&mut self) {
        if let Part::Tray(_) = self.library.shown().1 {
            self.turn_to(Part::Tray(self.tray.seen.clone()));
        }
    }

    pub fn set_tray(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        self.library.set_tray(&photos);
        self.look_into_tray();
        cx.notify();
    }

    fn change_tray(&mut self, after: Vec<u32>, cx: &mut Context<Self>) {
        let before = self.tray.photos.clone();
        self.set_tray(after.clone(), cx);
        self.editing.history.push(Step::Tray { before, after });
    }

    /// Puts the open or selected photos in it, or takes them out if all are there.
    pub fn collect(&mut self, cx: &mut Context<Self>) {
        let wanted = self.targets();
        if wanted.is_empty() {
            let words = match self.is_overview() {
                true => "Open one to put its photos in the tray",
                false => "Select photos to put them in the tray",
            };
            return self.say(words, cx);
        }
        if self.is_in_tray(&wanted) {
            return self.take_out_of_tray(wanted, cx);
        }
        // What's hidden stays where it is, also if that's open right now.
        let mut new = self.library.in_sight(&wanted);
        if new.is_empty() {
            return self.say("Photos that are hidden or in the trash can't be there", cx);
        }
        // From old to new, as they happened.
        let known: HashSet<u32> = self.tray.photos.iter().copied().collect();
        new.retain(|photo| !known.contains(photo));
        new.sort_by_key(|photo| self.library.taken(*photo));
        self.change_tray([&self.tray.photos[..], &new].concat(), cx);
        let all = text::photos(self.tray.seen.len() as u32);
        self.say(format!("{all} in the tray"), cx);
    }

    pub fn take_out_of_tray(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        let out: HashSet<u32> = photos.into_iter().collect();
        let mut left = self.tray.photos.clone();
        left.retain(|photo| !out.contains(photo));
        if left.len() < self.tray.photos.len() {
            self.change_tray(left, cx);
            self.say("Not in the tray any more. ⌘Z puts it back", cx);
        }
    }

    fn empty_tray(&mut self, cx: &mut Context<Self>) {
        self.change_tray(Vec::new(), cx);
        self.say("The tray is empty. ⌘Z puts everything back", cx);
    }

    /// Shows what's in it in the grid, and one of its photos if that's wanted.
    pub fn show_tray(&mut self, photo: Option<u32>, cx: &mut Context<Self>) {
        if !self.tray.is_there() {
            return self.say("Nothing is in the tray. Q puts photos there", cx);
        }
        if self.current().is_some() {
            self.close_photo(cx);
        }
        self.awaited = photo.map(|photo| (photo, Arrival::Selected));
        if self.is_tray_shown() {
            self.go_to_awaited(cx);
            return;
        }
        if !self.library.filter().is_off() {
            self.show_all(cx);
        }
        let to = (
            Some(EVERYTHING),
            Part::Tray(self.tray.seen.clone()),
            Show::Photos,
        );
        self.browsing.searching = None;
        self.browsing.trail.push(Hop {
            name: self.heading().0,
            from: self.library.shown(),
            photo: None,
            to: to.clone(),
            view: None,
        });
        self.library.show_only(to.0, to.1, to.2);
        cx.notify();
    }

    pub fn tray_photos(&self) -> Vec<u32> {
        self.tray.seen.to_vec()
    }

    /// How many pictures have room beside the buttons.
    fn room_in_tray(&self) -> usize {
        let room = &self.stage.borrow().room;
        let width = room.size.0 as f64 / room.scale.max(1.0);
        let room = width as f32 - SIDEBAR - BUTTONS;
        (room / (PICTURE + GAP)).max(1.0) as usize
    }

    /// Those that have a picture there: the last ones, if there's no room for all.
    fn pictured(&self) -> &[u32] {
        let seen = &self.tray.seen;
        &seen[seen.len().saturating_sub(self.room_in_tray())..]
    }

    /// Makes the pictures that are missing, or that look different by now.
    pub fn draw_tray(&mut self, cx: &mut Context<Self>) {
        if self.tray.making.is_some() {
            return;
        }
        let photos = self.pictured().to_vec();
        let edits = photos
            .iter()
            .map(|&photo| (photo, self.library.edit(photo)));
        let is_same = |photo: u32, edit: &Option<Arc<Edit>>| {
            let known = self.tray.pictures.get(&photo);
            known.is_some_and(|known| known.edit == *edit)
        };
        let new: Vec<_> = edits
            .filter(|(photo, edit)| !is_same(*photo, edit))
            .collect();
        if new.is_empty() {
            return;
        }
        let make = self.library.previewer();
        let work = cx.background_spawn(async move {
            let picture = |(photo, edit): (u32, Option<Arc<Edit>>)| {
                let how = edit
                    .as_ref()
                    .map(|edit| (**edit).clone())
                    .unwrap_or_default();
                let made = make(photo, &[how], SIZE);
                let made = made.ok().and_then(|mut made| made.pop());
                let image = made.map(image);
                (photo, Picture { edit, image })
            };
            new.into_iter().map(picture).collect::<Vec<_>>()
        });
        self.tray.making = Some(cx.spawn(async move |this, cx| {
            let made = work.await;
            let _ = this.update(cx, |this, cx| {
                this.tray.making = None;
                let pictures = &mut this.tray.pictures;
                let mut old: Vec<Picture> = made
                    .into_iter()
                    .filter_map(|(photo, picture)| pictures.insert(photo, picture))
                    .collect();
                let seen: HashSet<u32> = this.tray.seen.iter().copied().collect();
                old.extend(
                    pictures
                        .extract_if(|photo, _| !seen.contains(photo))
                        .map(|gone| gone.1),
                );
                for image in old.into_iter().filter_map(|picture| picture.image) {
                    cx.drop_image(image, None);
                }
                cx.notify();
            });
        }));
    }

    pub fn tray_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.tray.is_there() {
            return None;
        }
        let pictured = self.pictured();
        let more = self.tray.seen.len() - pictured.len();
        let count = self.tray.seen.len() as u32;
        // While photos are being chosen for a collage, that's what everything is about.
        let is_free = !self.is_gathering();
        Some(
            div()
                .id("tray")
                .flex_none()
                .h(px(HEIGHT))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .bg(rgb(PANEL))
                .border_t_1()
                .border_color(rgb(BORDER))
                .occlude()
                .child(
                    div().flex_none().w(px(62.0)).child("Tray").child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(SECONDARY))
                            .child(text::photos(count)),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(GAP))
                        .when(more > 0, |row| {
                            row.child(
                                div()
                                    .id("more in tray")
                                    .flex_none()
                                    .text_color(rgb(SECONDARY))
                                    .hover(|s| s.text_color(rgb(0xffffff)))
                                    .child(format!("+{}", text::thousands(more as u32)))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.show_tray(None, cx)),
                                    ),
                            )
                        })
                        .children(pictured.iter().map(|photo| self.in_tray(*photo, cx))),
                )
                .when(is_free, |bar| {
                    bar.child(
                        sign("play tray", Sign::Play)
                            .on_click(cx.listener(|this, _, _, cx| this.play_tray(cx))),
                    )
                    .child(button("tray collage", "Collage…").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.collage_of(this.tray_photos(), cx);
                        },
                    )))
                    .child(button("tray album", "Album…").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.choose_album(this.tray_photos(), None, cx);
                        },
                    )))
                    .child(button("tray export", "Export…").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.ask_how_to_export(this.tray_photos(), cx);
                        },
                    )))
                })
                .child(
                    button("show tray", "Show")
                        .on_click(cx.listener(|this, _, _, cx| this.show_tray(None, cx))),
                )
                .child(
                    button("empty tray", "Empty")
                        .on_click(cx.listener(|this, _, _, cx| this.empty_tray(cx))),
                ),
        )
    }

    /// One of the photos there. A click goes to it, and the cross takes it out.
    fn in_tray(&self, photo: u32, cx: &mut Context<Self>) -> Stateful<Div> {
        let picture = self.tray.pictures.get(&photo);
        let picture = picture.and_then(|picture| picture.image.clone());
        let group = format!("tray {photo}");
        div()
            .id(("in tray", photo))
            .group(group.clone())
            .relative()
            .flex_none()
            .size(px(PICTURE))
            .rounded_sm()
            .overflow_hidden()
            .bg(rgb(HOVER))
            .children(picture.map(|picture| img(picture).size_full().object_fit(ObjectFit::Cover)))
            .on_click(cx.listener(move |this, _, _, cx| this.show_tray(Some(photo), cx)))
            .child(
                div()
                    .id(("out of tray", photo))
                    .absolute()
                    .top_0()
                    .right_0()
                    .size(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_bl_sm()
                    .bg(rgba(0x000000b0))
                    .text_size(px(9.0))
                    .invisible()
                    .group_hover(group, |s| s.visible())
                    .child("✕")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.take_out_of_tray(vec![photo], cx);
                    })),
            )
    }

    /// The button that puts what's selected there. It's lit if all of it is.
    pub fn tray_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_in = self.is_in_tray(&self.targets());
        crate::dialog::chip("tray button", "Tray", is_in)
            .on_click(cx.listener(|this, _, _, cx| this.collect(cx)))
    }
}
