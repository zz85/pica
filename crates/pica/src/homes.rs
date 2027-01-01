//! From a photo to every place it's in: all photos, its event, the map, its folder,
//! its cloud library, its albums.

use crate::{
    browse::Hop,
    dialog::Dialog,
    text,
    views::Arrangement,
    views::caption,
    window::{ACCENT, HOVER, LINK, Pica, SECONDARY},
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
}

impl Homes {
    /// Goes up or down in the list. Nothing is chosen by that.
    pub fn step(&mut self, by: isize) -> bool {
        let count = self.places.len() as isize;
        self.at = (self.at as isize + by).rem_euclid(count) as usize;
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
            Self::Finder(_) => return ("Finder".into(), "The original".into()),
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
        let cursor = {
            let stage = self.stage.borrow();
            let selection = &stage.grid.selection;
            selection
                .cursor()
                .filter(|photo| selection.contains(*photo))
        };
        match self.current().or(cursor) {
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
                let at = found.details.latitude.zip(found.details.longitude)?;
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
        // Without the one that's on screen.
        let (source, part, show) = self.library.shown();
        places.retain(|place| match place {
            Place::List(home) => {
                (home.source, &home.part) != (source, &part) || matches!(show, Show::Event(_))
            }
            Place::Event { .. } => !matches!(show, Show::Event(_)),
            Place::Map { .. } | Place::Finder(_) => true,
        });
        if places.is_empty() {
            self.say("It isn't anywhere else", cx);
            return;
        }
        self.dialog = Some(Dialog::Homes(Homes { places, at: 0 }));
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
            div()
                .id(("link", id))
                .max_w(px(200.0))
                .truncate()
                .text_color(rgb(LINK))
                .hover(|link| link.underline())
                .child(words)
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
                        this.go_to_place(&Place::List(to.clone()), cx);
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
        self.go_to_place(&homes.places[homes.at], cx);
    }

    fn go_to_place(&mut self, place: &Place, cx: &mut Context<Self>) {
        let (photo, source, part, show) = match place {
            Place::Finder(location) => return cx.reveal_path(location),
            Place::Map { photo, source, .. } => {
                self.set_arrangement(Arrangement::Map);
                (*photo, *source, Part::All, Show::Photos)
            }
            Place::Event { photo, source, .. } => (*photo, *source, Part::All, Show::Event(*photo)),
            Place::List(home) => {
                if let Some(kind) = home.kind {
                    self.browsing.from = Some(kind);
                }
                // Events of an album or folder would only hide it again.
                let show = match home.part {
                    Part::All => self.arrangement.show(),
                    _ => Show::Photos,
                };
                let show = if show == Show::Events {
                    Show::Photos
                } else {
                    show
                };
                (home.photo, home.source, home.part.clone(), show)
            }
        };
        if self.current().is_some() {
            self.close_photo(cx);
        }
        if !self.library.filter().is_off() {
            self.show_all(cx);
        }
        self.browsing.searching = None;
        let (from, to) = (self.library.shown(), (source, part.clone(), show));
        // The map has the same list, seen in another way.
        if from != to && !matches!(place, Place::Map { .. }) {
            self.browsing.trail.push(Hop {
                name: self.heading().0,
                from,
                photo: Some(photo),
                to: to.clone(),
            });
        }
        self.places.insert(to, photo);
        let is_here = (source, &part, show) == (self.view.source, &self.view.part, self.view.show)
            && self.library.shown() == (source, part.clone(), show);
        self.library.show_only(source, part, show);
        self.awaited = Some((photo, true));
        if is_here {
            // Only on the map.
            let style = self.arrangement.style(&self.view.part, show);
            self.with_stage(cx, |stage| stage.grid.camera.set_style(style));
            self.go_to_awaited(cx);
        }
        cx.notify();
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
        div().mx(px(-8.0)).child(
            div()
                .id("homes")
                .max_h(px(420.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows),
        )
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
        let mut homes = Homes { places, at: 0 };
        homes.step(-1);
        assert_eq!(homes.at, 2);
        homes.step(1);
        assert_eq!(homes.at, 0);
        assert!(homes.choose(2) && homes.at == 1);
        assert!(!homes.choose(4) && !homes.choose(0) && homes.at == 1);
    }
}
