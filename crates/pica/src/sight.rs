//! What Pica itself sees in photos: things, others like them, and what to say about
//! them. That needs models, which are only downloaded if the user says so.

use crate::{
    browse::Arrival,
    dialog::{Dialog, choices},
    settings::Setting,
    system, text,
    window::{ACCENT, Pica, SECONDARY, button, overlay},
};
use gpui::{Context, Div, IntoElement, SharedString, Stateful, div, prelude::*, px, rgb};
use pica_library::{Description, Found, HAS_VISION, Kind, Model, Part, Readiness, Show, THINGS};
use std::sync::Arc;

/// The settings for whether searches and the page of people say what they could do with
/// a model.
const OFFER: &str = "sight.offer";
const OFFER_FACES: &str = "faces.offer";

/// What there is to say about the model at the bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
enum News {
    /// It could be there. The user may say no, but not where it's needed.
    Offer { can_decline: bool },
    /// So many bytes of it are.
    Coming(u64),
    /// It's still looking at photos.
    Looking,
}

fn offer(model: Model) -> &'static str {
    match model {
        Model::Faces => OFFER_FACES,
        _ => OFFER,
    }
}

impl Pica {
    /// Whether what's on screen comes from Pica's own eyes.
    fn is_about_things(&self) -> bool {
        self.albums_shown() == Some(Kind::Thing) || matches!(self.view.part, Part::Thing(_))
    }

    fn sight_news(&self) -> Option<(Model, News)> {
        if self.albums_shown() == Some(Kind::Person) && self.status.error.is_none() {
            // Services may know some already.
            let news = self.news_of(Model::Faces, !self.view.photos.is_empty());
            return news.map(|news| (Model::Faces, news));
        }
        let is_page = self.is_about_things();
        let is_search = match &self.view.part {
            Part::Found(found) => found.like.is_none(),
            _ => false,
        };
        if !is_page && !is_search || self.status.error.is_some() {
            return None;
        }
        let news = self.news_of(Model::Sight, !is_page);
        let news = news.filter(|news| is_page || *news != News::Looking);
        news.map(|news| (Model::Sight, news))
    }

    fn news_of(&self, model: Model, can_decline: bool) -> Option<News> {
        match self.status.model(model) {
            Readiness::Missing => {
                let declined = self.library.setting(offer(model)).as_deref() == Some("no");
                (!can_decline || !declined).then_some(News::Offer { can_decline })
            }
            Readiness::Coming(bytes) => Some(News::Coming(bytes)),
            Readiness::Ready => {
                let looking = match model {
                    Model::Faces => &self.status.meet,
                    _ => &self.status.recognize,
                };
                looking.is_some().then_some(News::Looking)
            }
        }
    }

    /// Whether there's a bar about that below the photos.
    pub fn has_sight_bar(&self) -> bool {
        self.sight_news().is_some() && self.stage.borrow().grid.selection.count() == 0
    }

    pub fn sight_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (model, news) = self.sight_news().filter(|_| self.has_sight_bar())?;
        let words = match news {
            News::Offer { .. } => match model {
                Model::Faces => "Pica could find out who's in your photos".to_owned(),
                _ => "Pica could find photos by what's in them".to_owned(),
            },
            News::Coming(bytes) => {
                format!("Getting the model: {}", progress(model, bytes))
            }
            News::Looking => {
                "Pica is still looking at your photos, so there may be more".to_owned()
            }
        };
        let mut buttons = Vec::new();
        match news {
            News::Offer { can_decline } => {
                if can_decline {
                    let decline = button("no model", "Not Now");
                    buttons.push(decline.on_click(cx.listener(move |this, _, _, cx| {
                        this.library.set_setting(offer(model), "no");
                        cx.notify();
                    })));
                }
                buttons.push(
                    button("get model", "Set Up…")
                        .bg(rgb(ACCENT))
                        .hover(|s| s.bg(rgb(0x3399ff)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.dialog = Some(Dialog::Model(model));
                            cx.notify();
                        })),
                );
            }
            News::Coming(_) => buttons.push(self.stop_model(model, cx)),
            News::Looking => {}
        }
        Some(
            overlay()
                .bottom(px(10.0))
                .left(px(10.0))
                .right(px(10.0))
                .min_h(px(32.0))
                .flex()
                .items_center()
                .gap_3()
                .occlude()
                .child(div().flex_1().min_w_0().truncate().child(words))
                .children(buttons),
        )
    }

    fn stop_model(&self, model: Model, cx: &mut Context<Self>) -> Stateful<Div> {
        button("stop model", "Stop").on_click(cx.listener(move |this, _, _, cx| {
            this.library.stop_model(model);
            cx.notify();
        }))
    }

    /// Why there's nothing on a page about things or people.
    pub fn nothing_seen(&self) -> Option<&'static str> {
        if self.albums_shown() == Some(Kind::Person) {
            return Some(match self.status.model(Model::Faces) {
                Readiness::Ready if self.library.is_meeting() => "Looking at your photos…",
                Readiness::Ready => "Nobody is on three of these photos or more",
                _ => "Nobody has looked for people in these photos yet",
            });
        }
        if !self.is_about_things() {
            return None;
        }
        Some(match self.status.model(Model::Sight) {
            Readiness::Ready if self.library.is_recognizing() => "Looking at your photos…",
            Readiness::Ready => "Nothing that Pica knows is in these photos",
            _ => "Nobody has looked for things in these photos yet",
        })
    }

    pub fn show_things(&mut self, cx: &mut Context<Self>) {
        let source = self.library.shown().0;
        self.show_part_of(source, Part::All, Show::Albums(Kind::Thing), cx);
    }

    /// Shows the photos that have the same thing in them as this one.
    fn show_thing(&mut self, thing: u8, photo: u32, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.close_photo(cx);
        }
        self.browsing.from = Some(Kind::Thing);
        self.awaited = Some((photo, Arrival::Selected));
        let source = self.library.shown().0;
        self.show_part_of(source, Part::Thing(thing), Show::Photos, cx);
    }

    /// The only photo that this can be about.
    fn target(&mut self, cx: &mut Context<Self>) -> Option<u32> {
        let found = match self.targets()[..] {
            [photo] => Some(photo),
            _ => self.current(),
        };
        if found.is_none() {
            self.say("Select one photo first", cx);
        }
        found
    }

    /// Finds photos that look like the open or selected one. Where only people are
    /// shown, asks who they are.
    pub fn find_similar(&mut self, cx: &mut Context<Self>) {
        if self.is_about_people() {
            return self.name_person(cx);
        }
        let Some(photo) = self.target(cx) else {
            return;
        };
        match self.status.model(Model::Sight) {
            Readiness::Ready => {}
            Readiness::Coming(_) => return self.say("Pica is still getting the model", cx),
            Readiness::Missing => {
                self.dialog = Some(Dialog::Model(Model::Sight));
                return cx.notify();
            }
        }
        let find = self.library.similar_finder();
        let source = self.library.shown().0;
        let found = cx.background_spawn(async move { find(source, photo) });
        self.browsing.searching = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.browsing.searching = None;
                match found {
                    Ok(Found { photos, .. }) if photos.len() < 2 => {
                        this.say("There's no other photo like this", cx);
                        this.go_on_searching(cx);
                    }
                    Ok(found) => {
                        if this.current().is_some() {
                            this.close_photo(cx);
                        }
                        let part = Part::Found(Arc::new(found));
                        this.library.show_only(source, part, Show::Photos);
                    }
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Writes captions for the open or selected photos, or stops doing that.
    pub fn describe_photos(&mut self, cx: &mut Context<Self>) {
        let photos = self.targets();
        if photos.is_empty() {
            return self.say("Select photos first", cx);
        }
        if self.status.model(Model::Captions) == Readiness::Missing {
            self.dialog = Some(Dialog::Model(Model::Captions));
            return cx.notify();
        }
        let count = self.library.describe_in_words(&photos);
        match (count, &photos[..]) {
            (0, _) => self.say("Stopped describing photos", cx),
            // What it says is in there.
            (_, [_]) if !self.has(Setting::Info) => self.toggle_info(cx),
            (_, [_]) => {}
            (count, _) => {
                let words = format!("Describing {}. D stops it", text::photos(count));
                self.say(words, cx);
            }
        }
    }

    /// Downloads a model, and then does what it was needed for.
    pub fn get_model(&mut self, model: Model, cx: &mut Context<Self>) {
        self.library.get_model(model);
        match model {
            Model::Captions => _ = self.library.describe_in_words(&self.targets()),
            Model::Upscalers => self.begin_upscaling(cx),
            Model::Depth => {
                self.set_depth(true, cx);
                self.resume_show(cx);
            }
            Model::Sight | Model::Faces => {}
        }
        cx.notify();
    }

    /// What Pica sees in a photo, and says about it.
    pub fn insight(&self, id: u32, photo: &Description, cx: &mut Context<Self>) -> Vec<Div> {
        let mut parts = Vec::new();
        parts.extend(photo.caption.as_ref().map(|caption| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(SharedString::from(caption.text.clone()))
                .when(!caption.tags.is_empty(), |list| {
                    let tags = caption.tags.join(", ");
                    let tags = div().text_color(rgb(SECONDARY)).child(tags);
                    list.child(tags.text_size(px(11.0)))
                })
        }));
        let things = photo.things.iter().filter_map(|&thing| {
            let name = THINGS.get(usize::from(thing))?.name;
            let chip = button(("thing", u64::from(thing)), name);
            Some(chip.on_click(cx.listener(move |this, _, _, cx| this.show_thing(thing, id, cx))))
        });
        let things: Vec<_> = things.collect();
        if !things.is_empty() {
            parts.push(choices(things));
        }
        parts
    }

    /// Downloads for this, at the bottom of the sidebar: what, how far, and both
    /// numbers.
    pub fn models_coming(&self) -> impl Iterator<Item = (String, String, u32, u32)> {
        let of = |model: Model| {
            let Readiness::Coming(bytes) = self.status.model(model) else {
                return None;
            };
            let what = format!("Getting {}", model.name());
            let percent = bytes * 100 / model.size();
            Some((what, progress(model, bytes), percent as u32, 100))
        };
        Model::ALL.into_iter().filter_map(of)
    }
}

/// "120 MB of 690 MB".
fn progress(model: Model, bytes: u64) -> String {
    format!("{} of {}", text::bytes(bytes), text::bytes(model.size()))
}

/// What a model is for, and what the button says that gets it.
pub fn title(model: Model) -> (&'static str, String) {
    let title = match model {
        Model::Sight => "Find Photos by What's in Them",
        Model::Captions => "Describe Photos in Words",
        Model::Faces => "Find People in Your Photos",
        Model::Upscalers => "Upscale Photos",
        Model::Depth => "Show Photos in 3D",
    };
    (title, format!("Download {}", text::bytes(model.size())))
}

pub fn explain(model: Model) -> Div {
    let does = match model {
        Model::Sight => {
            let does = format!(
                "Pica can look for {} things in your photos, such as dogs, boats and sunsets. \
                 It can find others that look like one, and whatever you search for.",
                THINGS.len()
            );
            match HAS_VISION {
                true => does,
                false => does + " Auto Picks and Clean Up need it, too.",
            }
        }
        Model::Captions => "Pica can write a sentence about a photo, and some words for what's \
                            in it. Searches look into those, too. Each photo takes a second or \
                            two."
            .to_owned(),
        Model::Faces => "Pica can look for faces in your photos, and put those together that \
                         are the same person's. You say who they are, and then find them by \
                         their names."
            .to_owned(),
        Model::Upscalers => "Pica can make photos two or four times as wide and high, and draw \
                             detail that plain scaling can't. A large one can take a minute. \
                             The original stays as it is, and you can always go back to it."
            .to_owned(),
        Model::Depth => "Pica can find out how near everything in a photo is. In slideshows, \
                         what's near then moves further than what's far away, as if you went \
                         past it. Move the mouse to look from elsewhere."
            .to_owned(),
    };
    explain_with(model, does)
}

/// What the same model says about how good photos are, for systems that can't.
pub fn explain_judge() -> Div {
    let does = "Pica can say which of your photos are the best, which could go, and what would \
                make an album. The same model finds photos by what's in them.";
    explain_with(Model::Sight, does.to_owned())
}

fn explain_with(model: Model, does: String) -> Div {
    let by = match model {
        Model::Sight => "Google",
        Model::Captions => "Liquid AI",
        Model::Faces => "DeepInsight",
        Model::Upscalers => "Phips",
        Model::Depth => "Lihe Yang and others",
    };
    let what = match model {
        Model::Upscalers => "two models",
        _ => "a model",
    };
    let they_work = match model {
        Model::Upscalers => "They work",
        _ => "It works",
    };
    let needs = format!(
        "That needs {what}: {} by {by}, from huggingface.co. {they_work} on {}, so your \
         photos stay here.",
        model.name(),
        system::COMPUTER
    );
    let words = |text: String| div().text_color(rgb(SECONDARY)).child(text);
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(words(does))
        .child(words(needs))
        .children((model == Model::Faces).then(|| {
            words("Its makers only allow research with it that isn't commercial.".to_owned())
        }))
}
