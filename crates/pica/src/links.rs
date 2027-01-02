//! Links to photos in cloud libraries. Some open them only for the user, and others for
//! anyone who has them, which is asked about first and can be stopped.

use crate::{
    clipboard::copy_words,
    dialog::{Dialog, chip, choices},
    text,
    window::{Pica, SECONDARY, button},
};
use anyhow::Result;
use gpui::{AppContext as _, Context, Div, FontWeight, div, prelude::*, px, rgb};
use pica_library::{Link, Linkable, MOST_LINKED, OpenLink, dates};

/// What's being found out about links, and for what.
#[derive(Default)]
pub struct Links {
    /// How many answers are on their way.
    asking: u32,
    /// What had been copied anywhere when a new link was asked for, by its number.
    before: Option<isize>,
}

impl Links {
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.asking > 0
    }
}

/// Photos that are about to get a link.
#[derive(Clone, Debug, PartialEq)]
pub struct Linking {
    photos: Vec<u32>,
    can: Linkable,
    /// Whether it's for anyone, and not only for the user.
    for_anyone: bool,
}

impl Linking {
    pub fn title(&self) -> String {
        format!("Link to {}", text::photos(self.photos.len() as u32))
    }

    pub fn yes(&self) -> &'static str {
        match self.for_anyone && self.can.link.is_none() {
            true => "Make Link",
            false => "Copy Link",
        }
    }
}

/// "this photo" or "these 3 photos".
fn these(photos: u32) -> String {
    match photos {
        1 => "this photo".into(),
        more => format!("these {}", text::photos(more)),
    }
}

/// What to do to a photo that's in no cloud library.
fn nowhere(photos: usize, can_upload: bool) -> String {
    let words = match photos {
        1 => "This photo isn't in a cloud library",
        _ => "None of these are in a cloud library",
    };
    match can_upload {
        true => format!("{words}. ⌘U uploads"),
        false => words.into(),
    }
}

/// What's said once links for the user are on the clipboard.
fn told(copied: usize, photos: usize) -> String {
    let words = match copied {
        1 => "Link copied. It only works for you".into(),
        _ => {
            let links = text::thousands(copied as u32);
            format!("{links} links copied. They only work for you")
        }
    };
    match photos - copied {
        0 => words,
        1 => format!("{words}. One photo isn't in a cloud library"),
        more => format!("{words}. {more} photos aren't in a cloud library"),
    }
}

impl Pica {
    /// The photos that a link should be about, if there aren't too many.
    fn link_targets(&mut self, cx: &mut Context<Self>) -> Option<Vec<u32>> {
        let photos = self.targets();
        if photos.len() > MOST_LINKED {
            let most = text::photos(MOST_LINKED as u32);
            self.say(format!("Links are for up to {most} at once"), cx);
            return None;
        }
        (!photos.is_empty()).then_some(photos)
    }

    /// Copies where the user sees the photos in a browser.
    pub fn copy_link(&mut self, cx: &mut Context<Self>) {
        if let Some(photos) = self.link_targets(cx) {
            self.copy_pages(photos, cx);
        }
    }

    /// Finds something out elsewhere, because that reads the library.
    fn find_out<T: Send + 'static>(
        &mut self,
        find: impl FnOnce() -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.links.asking += 1;
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { find() }).await;
            let _ = this.update(cx, |this, cx| {
                this.links.asking -= 1;
                match found {
                    Ok(found) => then(this, found, cx),
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_pages(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        let (pages, source) = (self.library.pages(), self.view.source);
        let count = photos.len();
        let copy = move |this: &mut Self, pages: Vec<String>, cx: &mut Context<Self>| {
            if pages.is_empty() {
                let words = nowhere(count, !this.upload_targets().is_empty());
                return this.say(words, cx);
            }
            copy_words(pages.join("\n"), cx);
            this.say(told(pages.len(), count), cx);
        };
        self.find_out(move || pages(&photos, source), copy, cx);
    }

    /// Asks who a link should be for.
    pub fn ask_link(&mut self, for_anyone: bool, cx: &mut Context<Self>) {
        self.commit(cx);
        let Some(photos) = self.link_targets(cx) else {
            return;
        };
        let (linker, source) = (self.library.linker(), self.view.source);
        let find = move || linker(&photos, source).map(|can| (photos, can));
        let show =
            move |this: &mut Self, (photos, can): (Vec<u32>, Linkable), cx: &mut Context<Self>| {
                if can.pages.is_empty() {
                    let words = nowhere(photos.len(), !this.upload_targets().is_empty());
                    return this.say(words, cx);
                }
                if for_anyone && can.sharer.is_none() {
                    return this.say(only_amazon(photos.len()), cx);
                }
                if this.dialog.is_none() && this.editing.typing.is_none() {
                    this.dialog = Some(Dialog::Link(Linking {
                        photos,
                        can,
                        for_anyone,
                    }));
                }
            };
        self.find_out(find, show, cx);
    }

    pub fn link_choices(&self, linking: &Linking, cx: &mut Context<Self>) -> Div {
        let Linking {
            photos,
            can,
            for_anyone,
        } = linking;
        let count = photos.len() as u32;
        let choice = |(name, anyone): (&'static str, bool)| {
            chip(name, name, *for_anyone == anyone).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Dialog::Link(linking)) = &mut this.dialog {
                    linking.for_anyone = anyone;
                }
                cx.notify();
            }))
        };
        let words = |words: String| div().text_color(rgb(SECONDARY)).child(words);
        let all = div().flex().flex_col().gap(px(10.0));
        let Some((_, sharer)) = &can.sharer else {
            return all
                .child(words(for_you(count, &can.pages)))
                .child(words(format!("{}.", only_amazon(photos.len()))));
        };
        let all = all.child(choices([("Only You", false), ("Anyone", true)].map(choice)));
        match &can.link {
            _ if !for_anyone => all.child(words(for_you(count, &can.pages))),
            Some(link) => all.child(words(known(link))).child(div().flex().child(
                button("stop sharing", "Stop Sharing").on_click(cx.listener(|this, _, _, cx| {
                    if let Some(Dialog::Link(linking)) = this.dialog.take() {
                        this.stop_links(linking.photos, cx);
                    }
                    cx.notify();
                })),
            )),
            None => all
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("Anyone who has the link can see {}.", these(count))),
                )
                .child(words(given(count, sharer)))
                .child(words("It works until you stop sharing.".into())),
        }
    }

    /// Makes the link, or copies the one there is.
    pub fn finish_link(&mut self, linking: Linking, cx: &mut Context<Self>) {
        let Linking {
            photos,
            can,
            for_anyone,
        } = linking;
        match (can.link, can.sharer) {
            _ if !for_anyone => self.copy_pages(photos, cx),
            (Some(link), _) => self.copy_open(&link, cx),
            (None, Some((source, _))) => {
                self.links.before = Some(self.clipboard.number());
                self.library.share(source, photos);
                self.say("Making a link…", cx);
            }
            (None, None) => {}
        }
    }

    /// Copies a link that works for anyone already.
    fn copy_open(&mut self, link: &OpenLink, cx: &mut Context<Self>) {
        copy_words(link.link.address.clone(), cx);
        self.say(open_told(link.photos), cx);
    }

    /// Copies a link that was just made, unless the user has copied something else since
    /// they asked for it. Returns what to say.
    pub fn copy_new(&mut self, link: &Link, photos: u32, cx: &mut Context<Self>) -> String {
        if self.links.before.take() != Some(self.clipboard.number()) {
            return "The link is ready. ⌥⌘L copies it".into();
        }
        copy_words(link.address.clone(), cx);
        open_told(photos)
    }

    /// Ends every link that shows some of the selected photos to others.
    pub fn stop_sharing(&mut self, cx: &mut Context<Self>) {
        self.stop_links(self.targets(), cx);
    }

    fn stop_links(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        if photos.is_empty() {
            return;
        }
        let (open, count) = (self.library.open_links(), photos.len());
        let stop = move |this: &mut Self, links: Vec<(i64, Vec<i64>)>, cx: &mut Context<Self>| {
            if links.is_empty() {
                let these = if count == 1 { "this photo" } else { "these" };
                return this.say(format!("No link from here shows {these} to others"), cx);
            }
            for (source, links) in links {
                this.library.set_shared(source, links, false, false);
            }
        };
        self.find_out(move || open(&photos), stop, cx);
    }

    /// Who can see the photo that's known best, if that's not only the user.
    pub fn sharing(&self, cx: &mut Context<Self>) -> Option<Div> {
        let link = self.open_link()?.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().text_color(rgb(0xb0b0b0)).child(known(&link)))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(button("copy open link", "Copy Link").on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.copy_open(&link, cx);
                            },
                        )))
                        .child(
                            button("stop sharing", "Stop Sharing")
                                .on_click(cx.listener(|this, _, _, cx| this.stop_sharing(cx))),
                        ),
                ),
        )
    }

    /// The newest link that shows that photo, or another version of it, to anyone.
    pub fn open_link(&self) -> Option<&OpenLink> {
        let (_, photo) = self.details.as_ref()?;
        let others = photo.others.iter().flat_map(|(_, other)| &other.links);
        photo
            .links
            .iter()
            .chain(others)
            .max_by_key(|link| link.since)
    }
}

/// What a link does that's only for the user.
fn for_you(photos: u32, pages: &[String]) -> String {
    let what = if photos == 1 { "the photo" } else { "them" };
    let at = pages.join(" or ");
    let each = if photos == 1 {
        ""
    } else {
        "One link for each. "
    };
    format!("{each}Opens {what} at {at}, once you've signed in there. It shows others nothing.")
}

fn only_amazon(photos: usize) -> String {
    let (is, it) = match photos {
        1 => ("this isn't", "photo"),
        _ => ("not all of these are", "photos"),
    };
    match pica_library::HAS_AMAZON {
        true => format!("Others can only see what's in Amazon Photos, and {is} there"),
        false => format!("Pica can't show others a {it} from here").replace("a photos", "photos"),
    }
}

/// What people get who have a link that works for anyone.
fn given(photos: u32, sharer: &str) -> String {
    let (original, they) = match photos {
        1 => ("the original, which", "it was"),
        _ => ("the originals, which", "they were"),
    };
    format!(
        "They don't have to sign in to {sharer}, and can pass it on. They may get {original} \
         can say where {they} taken. What you've changed in Pica isn't in there."
    )
}

/// What a link does that works for anyone.
fn known(link: &OpenLink) -> String {
    let since = dates::local(link.since).unwrap_or(link.since);
    let day = text::day(dates::day(since));
    let what = match link.photos {
        1 => "this photo".into(),
        more => format!("this and {} more", text::thousands(more - 1)),
    };
    format!("Anyone who has the link can see {what}, since {day}.")
}

/// What's said once such a link is on the clipboard.
fn open_told(photos: u32) -> String {
    format!("Link copied. Anyone who has it can see {}", these(photos))
}

/// What's said about links that were stopped, or work again. Also what undoing does.
pub fn stopped_told(links: usize, on: bool) -> (String, &'static str) {
    match (links, on) {
        (1, true) => ("The link works again".into(), "stops that"),
        (_, true) => (format!("{links} links work again"), "stops that"),
        (1, false) => (
            "The link shows nothing any more".into(),
            "has it work again",
        ),
        (_, false) => (
            format!("{links} links show nothing any more"),
            "has them work again",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(photos: u32) -> OpenLink {
        OpenLink {
            id: 1,
            volume: 1,
            link: Link {
                id: "link-1".into(),
                address: "https://example.com/share/link-1".into(),
            },
            // Noon, so that it's the same day almost everywhere.
            since: dates::from_iso("2026-03-04T12:00:00").unwrap().0,
            photos,
        }
    }

    #[test]
    fn links_say_who_can_open_them() {
        assert_eq!(told(1, 1), "Link copied. It only works for you");
        assert_eq!(
            told(2, 4),
            "2 links copied. They only work for you. 2 photos aren't in a cloud library"
        );
        assert!(told(1, 2).ends_with("One photo isn't in a cloud library"));
        assert_eq!(nowhere(1, false), "This photo isn't in a cloud library");
        assert_eq!(
            nowhere(3, true),
            "None of these are in a cloud library. ⌘U uploads"
        );
        assert_eq!(
            open_told(3),
            "Link copied. Anyone who has it can see these 3 photos"
        );
        let amazon = ["Amazon Photos".to_owned()];
        assert_eq!(
            for_you(1, &amazon),
            "Opens the photo at Amazon Photos, once you've signed in there. \
             It shows others nothing."
        );
        assert!(for_you(2, &amazon).starts_with("One link for each. Opens them at"));
        assert!(given(1, "Amazon Photos").contains("the original, which can say where it was"));
        assert!(given(2, "Amazon Photos").contains("the originals, which can say where they"));
        let known = known(&link(3));
        assert!(
            known.starts_with("Anyone who has the link can see this and 2 more, since"),
            "{known}"
        );
    }

    #[test]
    fn a_link_is_only_made_after_saying_so() {
        let sharer = Some((1, "Amazon Photos".to_owned()));
        let mut linking = Linking {
            photos: vec![1, 2],
            can: Linkable {
                pages: vec!["Amazon Photos".into()],
                sharer,
                link: None,
            },
            for_anyone: true,
        };
        assert_eq!(linking.title(), "Link to 2 photos");
        assert_eq!(linking.yes(), "Make Link");
        linking.for_anyone = false;
        assert_eq!(linking.yes(), "Copy Link");
        (linking.for_anyone, linking.can.link) = (true, Some(link(2)));
        assert_eq!(linking.yes(), "Copy Link");
    }
}
