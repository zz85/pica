//! All there is to know about one photo: where it is, what each place says about
//! it, and other versions of the same shot.

use crate::{
    settings::Setting,
    text,
    window::{BORDER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    Context, Div, FontWeight, IntoElement, MouseButton, SharedString, Stateful, div, prelude::*,
    px, relative, rgb,
};
use pica_library::{Copy, Description};

impl Pica {
    /// Shows or hides the card.
    pub fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.switch(Setting::Info, cx);
        self.look_up(cx);
    }

    /// Shows where a photo was taken.
    pub fn show_on_map(&mut self, cx: &mut Context<Self>) {
        let photo = self.details.as_ref().map(|(_, photo)| photo);
        match photo.and_then(|photo| photo.position().or(photo.guess)) {
            Some(position) => cx.open_url(&map(position)),
            None => self.say("Nobody noted where this was taken", cx),
        }
    }

    /// Says that the selected photos are the same shot.
    pub fn link_selected(&mut self, cx: &mut Context<Self>) {
        let photos = self.targets();
        if photos.len() < 2 {
            self.say("Select two photos or more", cx);
            return;
        }
        self.library.link(&photos, true);
        self.say("One photo from now on", cx);
    }

    /// Says that a photo isn't the same shot as its other versions.
    fn unlink(&mut self, photo: u32, cx: &mut Context<Self>) {
        let mut photos = self.library.versions(photo);
        photos.retain(|other| *other != photo);
        photos.insert(0, photo);
        self.library.link(&photos, false);
        self.say("Two photos from now on", cx);
        self.look_up(cx);
    }

    /// The card above everything else, in the corner.
    pub fn info(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.has(Setting::DockedInfo) && self.stage.borrow().panel.is_on() {
            return None;
        }
        let card = self.info_card("info", cx)?;
        Some(
            card.absolute()
                .right(px(10.0))
                .bottom(px(50.0))
                .w(px(300.0))
                .max_h(px(520.0))
                .rounded_lg()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .shadow_lg()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        )
    }

    /// The same as a part of the panel, if that's where the user wants it. Leaves
    /// most of the room to the adjustments.
    pub fn docked_info(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.has(Setting::DockedInfo) {
            return None;
        }
        let part = self.info_card("docked info", cx)?;
        Some(
            part.flex_none()
                .max_h(relative(0.38))
                .border_b_1()
                .border_color(rgb(BORDER)),
        )
    }

    fn info_card(&self, name: &'static str, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (id, photo) = self.details.as_ref().filter(|_| self.has(Setting::Info))?;
        let position = photo.position().or(photo.guess);
        let guessed = photo.position().is_none() && photo.guess.is_some();
        let faces = self.faces(*id, photo, cx);
        let insight = self.insight(*id, photo, cx);
        let links = self.links(usize::MAX, cx);
        let sharing = self.sharing(cx);
        let observations = self.observations(*id, &photo.things, cx);
        let mut words = text::details(photo).into_iter();
        let title = words.next().unwrap_or_default();
        // Where it is follows below.
        words.next_back();
        let lens = text::lens(&photo.details).map(str::to_owned);
        let words = words.chain(lens);
        let hidden_too = self.lock.is_open();
        let others = photo.others.iter().map(|(other, version)| {
            let id = *other;
            div()
                .pt(px(10.0))
                .border_t_1()
                .border_color(rgb(BORDER))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(version_name(photo, version)),
                        )
                        .child(
                            button(("different", id as u64), "Not the Same")
                                .on_click(cx.listener(move |this, _, _, cx| this.unlink(id, cx))),
                        ),
                )
                .children(version.copies.iter().map(|one| copy(one, hidden_too)))
        });
        Some(
            div()
                .id(name)
                .overflow_y_scroll()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .id("close info")
                                .text_color(rgb(SECONDARY))
                                .hover(|s| s.text_color(rgb(0xffffff)))
                                .child("×")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_info(cx))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .text_color(rgb(0xb0b0b0))
                        .children(words)
                        .children(self.about_upscaled(*id))
                        .children(text::whereabouts(photo))
                        .when(guessed, |about| {
                            about.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(SECONDARY))
                                    .child("Going by photos taken around the same time"),
                            )
                        }),
                )
                .children(links.map(|links| links.flex_wrap()))
                .children(sharing)
                .children(faces)
                .children(insight)
                .children(observations)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .child(
                            button("home", "Show In…")
                                .on_click(cx.listener(|this, _, _, cx| this.ask_home(cx))),
                        )
                        .child(
                            button("similar", "More Like This")
                                .on_click(cx.listener(|this, _, _, cx| this.find_similar(cx))),
                        )
                        .when(photo.caption.is_none(), |buttons| {
                            buttons.child(
                                button("describe", "Describe").on_click(
                                    cx.listener(|this, _, _, cx| this.describe_photos(cx)),
                                ),
                            )
                        })
                        .children(position.map(|position| {
                            button("map", "Open in Maps")
                                .on_click(move |_, _, cx| cx.open_url(&map(position)))
                        })),
                )
                .children(photo.copies.iter().map(|one| copy(one, hidden_too)))
                .children(others),
        )
    }
}

/// Where Apple's map shows a place.
fn map((latitude, longitude): (f64, f64)) -> String {
    let at = format!("{latitude:.6},{longitude:.6}");
    format!("https://maps.apple.com/?ll={at}&q={at}")
}

/// How another version differs from this one.
fn version_name(photo: &Description, version: &Description) -> SharedString {
    let size = |of: &Description| of.details.width as u64 * of.details.height as u64;
    let (own, other) = (size(photo), size(version));
    let dimensions = format!("{} × {}", version.details.width, version.details.height);
    match (own, other) {
        (_, 0) => "Another version".into(),
        (0, _) => dimensions.into(),
        _ if other < own => format!("Smaller, {dimensions}").into(),
        _ if other > own => format!("Larger, {dimensions}").into(),
        _ => "Same size, another file".into(),
    }
}

/// One place where a photo is. That it's hidden there is only said if hidden photos
/// can be seen.
fn copy(copy: &Copy, hidden_too: bool) -> Div {
    let mut about = vec![text::bytes(copy.size as u64)];
    about.extend(copy.uploaded.map(|at| {
        let day = pica_library::dates::day(at);
        format!("uploaded {}", text::day(day))
    }));
    let signs = [
        (copy.favorite, "a favorite"),
        (copy.hidden && hidden_too, "hidden"),
        (copy.trashed, "in its trash"),
        (copy.reduced, "made smaller"),
    ];
    about.extend(signs.iter().filter(|s| s.0).map(|s| s.1.to_owned()));
    let small = |words: String| {
        div()
            .text_size(px(11.0))
            .text_color(rgb(SECONDARY))
            .child(words)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().child(copy.drive.clone()))
        .child(small(copy.path.clone()))
        .child(small(about.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pica_library::media::Details;

    #[test]
    fn versions_are_told_apart_by_their_size() {
        let of = |width, height| Description {
            taken: 0,
            dated: 1,
            details: Details {
                width,
                height,
                ..Details::default()
            },
            copies: Vec::new(),
            others: Vec::new(),
            albums: Vec::new(),
            links: Vec::new(),
            caption: None,
            things: Vec::new(),
            faces: Vec::new(),
            guess: None,
        };
        let name = |a, b| version_name(&of(a, a), &of(b, b));
        assert_eq!(name(400, 200), "Smaller, 200 × 200");
        assert_eq!(name(200, 400), "Larger, 400 × 400");
        assert_eq!(name(200, 200), "Same size, another file");
        assert_eq!(name(200, 0), "Another version");
    }
}
