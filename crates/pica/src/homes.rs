//! From a photo to every place it's in: all photos, its event, the map, its folder,
//! its cloud library, its albums.

use crate::{
    browse::{Arrival, Hop, List},
    dialog::Dialog,
    system, text,
    views::{Arrangement, arrangements, caption},
    window::{ACCENT, HOVER, LINK, Pica, SECONDARY, called},
};
use gpui::{Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px, rgb};
use pica_library::{Description, EVERYTHING, Home, Kind, Part, Show, events};
use std::path::PathBuf;

/// How many of them have a number to press.
const NUMBERS: usize = 9;
/// How many links fit next to what else there is to say about a photo.
const LINKS: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    List(Home),
    /// The event it's part of, and what to say about it.
    Event {
        photo: u32,
        source: Option<i64>,
        about: String,
    },
    /// Where it was taken, and what that's called.
    Map {
        photo: u32,
        source: Option<i64>,
        about: String,
    },
    Finder(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Homes {
    places: Vec<Place>,
    at: usize,
    /// How to show it there.
    view: Arrangement,
}

impl Homes {
    /// Goes up or down in the list. Nothing is chosen by that.
    pub fn step(&mut self, by: isize) -> bool {
        let count = self.places.len() as isize;
        self.at = (self.at as isize + by).rem_euclid(count) as usize;
        false
    }

    /// Goes through the ways to show it.
    pub fn turn(&mut self, by: isize) -> bool {
        self.view = self.view.beside(by);
        false
    }

    /// Returns whether there is one with this number, counted from 1.
    pub fn choose(&mut self, number: usize) -> bool {
        let is_one = (1..=self.places.len()).contains(&number);
        if is_one {
            self.at = number - 1;
        }
        is_one
    }
}

impl Place {
    /// What it's called, and what else to say about it.
    fn words(&self) -> (SharedString, SharedString) {
        let home = match self {
            Self::List(home) => home,
            Self::Event { about, .. } => return ("Event".into(), about.clone().into()),
            Self::Map { about, .. } => return ("Map".into(), about.clone().into()),
            Self::Finder(_) => return (system::FILES.into(), "The original".into()),
        };
        let of = |what: &str| match home.within.is_empty() {
            true => what.to_owned(),
            false => format!("{what} · {}", without_start(&home.within)),
        };
        let what = |kind| match kind {
            Kind::Album => "Album",
            Kind::Person => "Person",
            Kind::Place => "Place",
            Kind::Thing => "Thing",
        };
        let name = home.name.clone().into();
        match (&home.part, home.kind, home.source) {
            (_, Some(kind), _) => (name, of(what(kind)).into()),
            (Part::Folder(_), ..) => (name, of("Folder").into()),
            (Part::Hidden, ..) => (name, "Hidden there".into()),
            (Part::Trash, ..) => (name, "In its trash".into()),
            (_, _, None) => ("Library".into(), "".into()),
            (_, _, Some(EVERYTHING)) => ("All Photos".into(), "".into()),
            _ => (name, "Cloud library".into()),
        }
    }

    /// The list to go to, the photo there, and how that's arranged. There's none in
    /// Finder.
    fn list(&self, view: Arrangement) -> Option<(List, u32, Arrangement)> {
        Some(match self {
            Self::Finder(_) => return None,
            Self::Map { photo, source, .. } => {
                let list = (*source, Part::All, Show::Photos);
                (list, *photo, Arrangement::Map)
            }
            Self::Event { photo, source, .. } => {
                let show = match view {
                    // Among the others.
                    Arrangement::Events => Show::Events,
                    _ => Show::Event(*photo),
                };
                ((*source, Part::All, show), *photo, view)
            }
            Self::List(home) => {
                let list = (home.source, home.part.clone(), view.show());
                (list, home.photo, view)
            }
        })
    }
}

/// The end of a path says more than its beginning.
fn without_start(path: &str) -> String {
    const ROOM: usize = 40;
    let mut rest = path;
    while rest.chars().count() > ROOM
        && let Some((_, shorter)) = rest.split_once('/')
    {
        rest = shorter;
    }
    match rest.len() == path.len() {
        true => path.to_owned(),
        false => format!("…/{rest}"),
    }
}

impl Pica {
    /// Offers every place that the open or selected photo is in.
    pub fn ask_home(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        match self.current().or(self.cursor()) {
            Some(photo) => self.find_homes(photo, cx),
            None => self.say("Select a photo first", cx),
        }
    }

    pub fn find_homes(&mut self, photo: u32, cx: &mut Context<Self>) {
        let find = self.library.home_finder();
        let describe = self.library.describer();
        let found = cx.background_spawn(async move {
            let found = describe(photo).ok();
            let place = found.as_ref().and_then(|found| {
                let at = found.position().or(found.guess)?;
                let at = (at.0 as f32, at.1 as f32);
                let name = events::name_places([at].into_iter());
                Some(name.unwrap_or("Far from any town".into()))
            });
            let location = found.and_then(|found| {
                let mut copies = found.copies.into_iter();
                copies.find_map(|copy| copy.location)
            });
            find(photo).map(|homes| (homes, place, location))
        });
        self.browsing.finding = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.browsing.finding = None;
                match found {
                    Ok((homes, place, location)) => {
                        this.offer(photo, homes, (place, location), cx);
                    }
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
            });
        }));
    }

    fn offer(
        &mut self,
        photo: u32,
        homes: Vec<Home>,
        (place, location): (Option<String>, Option<PathBuf>),
        cx: &mut Context<Self>,
    ) {
        let mut homes = homes;
        homes.retain(|home| home.part != Part::Hidden || self.lock.is_open());
        // An event is made of what's on screen, or else in the largest of them.
        let whole = homes
            .iter()
            .find(|home| matches!(home.part, Part::All | Part::Folder(_)));
        let about = self.about_event(photo);
        let event = whole.map(|home| Place::Event {
            photo: about.as_ref().map_or(home.photo, |_| photo),
            source: about.as_ref().map_or(home.source, |_| self.view.source),
            about: about.unwrap_or("Everything from the same occasion".into()),
        });
        let map = whole.zip(place).map(|(home, about)| Place::Map {
            photo: home.photo,
            source: home.source,
            about,
        });
        let mut places: Vec<Place> = homes.into_iter().map(Place::List).collect();
        let after = places.iter().take_while(|place| match place {
            Place::List(home) => {
                matches!(home.source, None | Some(EVERYTHING)) && home.part == Part::All
            }
            _ => false,
        });
        let after = after.count();
        places.splice(after..after, event.into_iter().chain(map));
        places.extend(location.map(Place::Finder));
        // Without the one that's on screen, unless it's going to look different.
        let view = self.plain_arrangement();
        let shown = self.library.shown();
        let style = |list: &List, view: Arrangement| view.style(&list.1, list.2);
        let now = style(&shown, self.arrangement);
        places.retain(|place| match (place, place.list(view)) {
            (Place::Event { .. }, _) if matches!(shown.2, Show::Event(_)) => false,
            (_, Some((list, _, view))) => list != shown || style(&list, view) != now,
            (_, None) => true,
        });
        if places.is_empty() {
            self.say("It isn't anywhere else", cx);
            return;
        }
        let at = 0;
        self.dialog = Some(Dialog::Homes(Homes { places, at, view }));
        cx.notify();
    }

    /// The event a photo is in, if that's known from what's on screen.
    fn about_event(&self, photo: u32) -> Option<String> {
        let position = self.stage.borrow().grid.position_of(photo);
        let is_known = matches!(self.view.show, Show::Photos | Show::Events)
            && matches!(self.view.part, Part::All);
        let event = position
            .filter(|_| is_known)
            .and_then(|at| self.view.event_at(at));
        event.map(|event| {
            let caption = caption(event);
            format!("{} · {}", caption.title, text::photos(event.photos))
        })
    }

    /// The name of a photo, links to where it is, and what else is known about it, for
    /// a bar.
    pub fn about_photo(&self, photo: &Description, cx: &mut Context<Self>) -> Div {
        let links = self.links(LINKS, cx);
        let mut words = text::details(photo);
        if links.is_some() {
            // They say more than the names of drives.
            words.pop();
        }
        let mut words = words.into_iter().map(|part| {
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_color(rgb(SECONDARY))
                .child(part)
        });
        let name = words.next().map(|name| {
            name.font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(0xffffff))
        });
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .gap_4()
            .children(name)
            .children(links)
            .children(words)
    }

    /// Names the lists that the photo is in: folders, cloud libraries and albums. A
    /// click on one goes there. There's nothing to click for what's on screen.
    pub fn links(&self, most: usize, cx: &mut Context<Self>) -> Option<Div> {
        let shown = self.library.shown();
        let is_told = |home: &&Home| match (&home.part, home.kind) {
            // Those have all photos anyway.
            (Part::All, _) => !matches!(home.source, None | Some(EVERYTHING)),
            (Part::Hidden, _) => self.lock.is_open(),
            (Part::Thing(_), _) | (_, Some(Kind::Person | Kind::Thing)) => false,
            _ => true,
        };
        let homes: Vec<&Home> = self.browsing.homes.iter().filter(is_told).collect();
        let more = homes.len().saturating_sub(most);
        let link = |id: usize, words: String| -> Stateful<Div> {
            let words = SharedString::from(words);
            let link = div()
                .id(("link", id))
                .max_w(px(200.0))
                .truncate()
                .text_color(rgb(LINK))
                .hover(|link| link.underline())
                .child(words.clone());
            called(link, words)
        };
        let last = homes.len().min(most).saturating_sub(1);
        let links = homes.iter().take(most).enumerate().map(|(at, home)| {
            let is_here = (home.source, &home.part) == (shown.0, &shown.1);
            let words = match home.part {
                Part::Hidden => format!("{}, hidden", home.name),
                Part::Trash => format!("{}, in its trash", home.name),
                _ => home.name.clone(),
            };
            let to = (*home).clone();
            let name = match is_here && !matches!(shown.2, Show::Event(_)) {
                true => div().truncate().child(words).into_any_element(),
                false => link(at, words)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let view = this.plain_arrangement();
                        this.go_to_place(&Place::List(to.clone()), view, cx);
                    }))
                    .into_any_element(),
            };
            div()
                .flex()
                .gap_1()
                .text_color(rgb(SECONDARY))
                .when(at == 0, |link| link.child("in"))
                .child(name)
                .when(at < last, |link| link.child("·"))
        });
        let links: Vec<Div> = links.collect();
        let more = (more > 0).then(|| {
            link(most, format!("+{more}")).on_click(cx.listener(|this, _, _, cx| this.ask_home(cx)))
        });
        let line = div().flex_none().flex().gap_1().children(links);
        (!homes.is_empty()).then(|| line.children(more))
    }

    /// Shows a photo in the chosen place.
    pub fn go_home(&mut self, homes: Homes, cx: &mut Context<Self>) {
        self.go_to_place(&homes.places[homes.at], homes.view, cx);
    }

    fn go_to_place(&mut self, place: &Place, view: Arrangement, cx: &mut Context<Self>) {
        if let Place::Finder(location) = place {
            return cx.reveal_path(location);
        }
        let Some((to, photo, view)) = place.list(view) else {
            return;
        };
        if let Place::List(Home {
            kind: Some(kind), ..
        }) = place
        {
            self.browsing.from = Some(*kind);
        }
        if self.current().is_some() {
            self.close_photo(cx);
        }
        if !self.library.filter().is_off() {
            self.show_all(cx);
        }
        let from = self.library.shown();
        if from != to || view != self.arrangement {
            // The same photos, seen in another way.
            let is_near =
                (from.0, &from.1) == (to.0, &to.1) && matches!(from.2, Show::Photos | Show::Events);
            self.browsing.trail.push(Hop {
                name: match is_near {
                    true => self.arrangement.name().into(),
                    false => self.heading().0,
                },
                from,
                photo: Some(photo),
                to: to.clone(),
                view: Some(self.arrangement),
            });
        }
        self.places.insert(to.clone(), photo);
        self.awaited = Some((photo, Arrival::Selected));
        self.show_list(to, view, cx);
    }

    pub fn home_choices(&self, homes: &Homes, cx: &mut Context<Self>) -> Div {
        let rows = homes.places.iter().enumerate().map(|(at, place)| {
            let chosen = at == homes.at;
            let (name, about) = place.words();
            let quiet = rgb(if chosen { 0xffffff } else { SECONDARY });
            div()
                .id(("home", at))
                .px(px(8.0))
                .py(px(5.0))
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .when(chosen, |row| row.bg(rgb(ACCENT)))
                .when(!chosen, |row| row.hover(|s| s.bg(rgb(HOVER))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(name))
                        .when(!about.is_empty(), |words| {
                            words.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(quiet)
                                    .truncate()
                                    .child(about),
                            )
                        }),
                )
                .when(at < NUMBERS, |row| {
                    row.child(div().text_color(quiet).child((at + 1).to_string()))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Dialog::Homes(homes)) = &mut this.dialog {
                        homes.at = at;
                    }
                    this.accept(cx);
                }))
        });
        let rows = div().mx(px(-8.0)).child(
            div()
                .id("homes")
                .max_h(px(420.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows),
        );
        let choose = |this: &mut Self, to, cx: &mut Context<Self>| {
            if let Some(Dialog::Homes(homes)) = &mut this.dialog {
                homes.view = to;
            }
            cx.notify();
        };
        // Those are what they are.
        let matters = matches!(
            homes.places.get(homes.at),
            Some(Place::List(_) | Place::Event { .. })
        );
        let views = div()
            .id("views")
            .flex()
            .items_center()
            .justify_between()
            .when(!matters, |views| views.opacity(0.35))
            .child(arrangements(homes.view, choose, cx))
            .child(div().text_color(rgb(SECONDARY)).child("V"));
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(views)
            .child(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_told_apart() {
        let home = |source, part, name: &str, within: &str, kind| {
            Place::List(Home {
                photo: 0,
                source,
                part,
                name: name.into(),
                within: within.into(),
                kind,
            })
        };
        let words = |place: Place| {
            let (name, about) = place.words();
            format!("{name}|{about}")
        };
        assert_eq!(words(home(None, Part::All, "", "", None)), "Library|");
        let all = home(Some(EVERYTHING), Part::All, "", "", None);
        assert_eq!(words(all), "All Photos|");
        let cloud = |part| home(Some(3), part, "Google Photos", "", None);
        assert_eq!(words(cloud(Part::All)), "Google Photos|Cloud library");
        assert_eq!(words(cloud(Part::Trash)), "Google Photos|In its trash");
        let album = |within| home(Some(3), Part::Album(1), "Trip", within, Some(Kind::Album));
        assert_eq!(words(album("")), "Trip|Album");
        assert_eq!(words(album("Amazon")), "Trip|Album · Amazon");

        let folder = "Drive · Users/me/Pictures/2026/03 March/Lisbon with everyone";
        let folder = home(Some(3), Part::Album(1), "", folder, Some(Kind::Album));
        let about = "|Album · …/2026/03 March/Lisbon with everyone";
        assert_eq!(words(folder), about);

        let places = vec![album(""), cloud(Part::All), Place::Finder("/a".into())];
        let view = Arrangement::Grid;
        let mut homes = Homes {
            places,
            at: 0,
            view,
        };
        homes.step(-1);
        assert_eq!(homes.at, 2);
        homes.step(1);
        assert_eq!(homes.at, 0);
        assert!(homes.choose(2) && homes.at == 1);
        assert!(!homes.choose(4) && !homes.choose(0) && homes.at == 1);
        assert!(!homes.turn(1) && homes.view == Arrangement::Gallery);
        assert!(!homes.turn(-2) && homes.view == Arrangement::Map);
    }

    #[test]
    fn a_place_can_be_shown_in_every_way() {
        let (photo, source, about) = (7, Some(3), String::new());
        let event = Place::Event {
            photo,
            source,
            about: about.clone(),
        };
        let map = Place::Map {
            photo,
            source,
            about,
        };
        let list = |place: &Place, view| {
            let ((.., show), photo, view) = place.list(view).unwrap();
            assert_eq!(photo, 7);
            (show, view)
        };
        for view in Arrangement::ALL {
            // The map is one whatever else was chosen.
            assert_eq!(list(&map, view), (Show::Photos, Arrangement::Map));
            let show = match view {
                Arrangement::Events => Show::Events,
                _ => Show::Event(7),
            };
            assert_eq!(list(&event, view), (show, view));
            assert_eq!(Place::Finder("/a".into()).list(view), None);
        }
    }
}
