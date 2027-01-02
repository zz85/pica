//! Getting around in cloud libraries: their favorites, albums, people, places and
//! things. And searching, and showing only what's in some places.

use crate::{
    clouds::Seen,
    dialog::caret,
    editing::Field,
    settings::Setting,
    suggest,
    views::Arrangement,
    window::{ACCENT, BACKGROUND, BORDER, HOVER, PANEL, Pica, SECONDARY},
};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, MouseButton, SharedString, Stateful, Task,
    div, prelude::*, px, rgb,
};
use pica_library::{
    Contents, EVERYTHING, Filter, Found, Home, Kind, Model, Part, Readiness, Show, Source, thing_of,
};
use std::{collections::HashSet, sync::Arc};

/// Where the user is, and how they got there.
#[derive(Default)]
pub struct Browsing {
    /// The kind of album they looked through before opening one.
    pub from: Option<Kind>,
    /// Waiting for what a search finds.
    pub searching: Option<Task<()>>,
    /// Where they were when they began to type what to look for.
    pub before: Option<List>,
    /// Looks for what they've typed so far.
    pub typed: Option<Task<()>>,
    /// The same for every place that a photo is in.
    pub finding: Option<Task<()>>,
    /// Every list that the open or selected photo is in.
    pub homes: Vec<Home>,
    /// Where they came from, if they went after a photo, and before that.
    pub trail: Vec<Hop>,
    /// The grid or the gallery, whichever was there before something else.
    pub plain: Arrangement,
    /// Whether the list of places is open.
    pub places: bool,
    /// The sources with a list of what's in them below their names.
    pub unfolded: HashSet<i64>,
    /// What a cloud service sees in the selected photo.
    pub seen: Option<Seen>,
}

/// What a list is of, and how it's shown.
pub type List = (Option<i64>, Part, Show);

/// From one list to another, to see a photo there.
pub struct Hop {
    pub from: List,
    /// What that's called.
    pub name: SharedString,
    /// None if it wasn't about a photo.
    pub photo: Option<u32>,
    pub to: List,
    /// How that was arranged, if it's to be like that again.
    pub view: Option<Arrangement>,
}

/// What happens to a photo once it's in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrival {
    /// It's only to be seen.
    Seen,
    /// It's selected, and on the map close enough to see where it is.
    Selected,
    /// It's selected, where the user left the map.
    Back,
}

impl Browsing {
    /// Whether a service is still to say what it sees in a photo, or what else it finds.
    #[cfg(feature = "shot")]
    pub fn is_asking(&self) -> bool {
        let seen = self.seen.as_ref();
        self.searching.is_some() || seen.is_some_and(|seen| seen.asking.is_some())
    }
}

/// What an album of a kind is called, and several of them.
fn names(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Album => ("album", "Albums"),
        Kind::Person => ("person", "People"),
        Kind::Place => ("place", "Places"),
        Kind::Thing => ("thing", "Things"),
    }
}

/// "12 albums", or "1 person".
pub fn count(kind: Kind, count: u32) -> String {
    let (one, many) = names(kind);
    match count {
        1 => format!("1 {one}"),
        _ => format!("{} {}", crate::text::thousands(count), many.to_lowercase()),
    }
}

impl Pica {
    /// Whether albums are shown, one photo for each.
    pub fn albums_shown(&self) -> Option<Kind> {
        match self.view.show {
            Show::Albums(kind) => Some(kind),
            _ => None,
        }
    }

    /// What part of the source is shown, for the title. None if it's all of it.
    pub fn part_name(&self) -> Option<SharedString> {
        let named = || self.view.name.clone().unwrap_or_default();
        Some(match (&self.view.part, self.albums_shown()) {
            (Part::All, None) => return None,
            (Part::All, Some(kind)) => names(kind).1.into(),
            (Part::Favorites, _) => "Favorites".into(),
            (Part::Videos, _) => "Videos".into(),
            (Part::Hidden, _) => "Hidden".into(),
            (Part::Trash, _) => "Trash".into(),
            (Part::Shared, _) => "Shared".into(),
            (Part::Album(_), _) if self.person_shown().is_some() && named().is_empty() => {
                "No name".into()
            }
            (Part::Album(_) | Part::Thing(_) | Part::Folder(_), _) => named().into(),
            (Part::Found(found), _) if found.like.is_some() => "Similar Photos".into(),
            (Part::Found(_), _) => format!("“{}”", named()).into(),
            (Part::Faulty(_), _) => "Clean Up".into(),
            (Part::Ideas(_), _) => "Suggested Albums".into(),
            (Part::Idea(idea, _), _) => suggest::title(idea).into(),
            (Part::Among(among), _) => among.name.clone().into(),
            (Part::Tray(_), _) => "Tray".into(),
            (Part::OnDay(day), _) => self.day_title(*day).into(),
        })
    }

    fn show_part(&mut self, part: Part, show: Show, cx: &mut Context<Self>) {
        self.show_part_of(self.library.shown().0, part, show, cx);
    }

    pub fn show_part_of(
        &mut self,
        source: Option<i64>,
        part: Part,
        show: Show,
        cx: &mut Context<Self>,
    ) {
        (self.browsing.searching, self.browsing.typed) = (None, None);
        self.library.show_only(source, part, show);
        cx.notify();
    }

    /// Opens the album that a photo stands for.
    pub fn open_album(&mut self, photo: u32, cx: &mut Context<Self>) {
        let position = self.stage.borrow().grid.position_of(photo);
        let album = position.and_then(|at| self.view.albums.get(at as usize));
        if let (Some(&number), Part::Ideas(_)) = (album, &self.view.part) {
            self.open_idea(number as usize, cx);
        } else if let Some(&album) = album {
            self.browsing.from = self.albums_shown();
            let part = thing_of(album).map_or(Part::Album(album), Part::Thing);
            self.show_part(part, Show::Photos, cx);
        }
    }

    /// Where one step back leads from here, inside of a source, and what that's
    /// called.
    pub fn way_out(&self) -> Option<(List, SharedString)> {
        let shown = self.library.shown();
        // Back to what was found, for example.
        if let Some(step) = self.browsing.trail.last().filter(|step| step.to == shown) {
            return Some((step.from.clone(), step.name.clone()));
        }
        let (source, part, show) = shown;
        let all = self.arrangement.show();
        let photos = match self.arrangement {
            Arrangement::Events => "Events",
            Arrangement::Map => "Map",
            _ => "Photos",
        };
        let scope = &self.suggesting.scope;
        let (part, show, name) = match (part, show) {
            (Part::Idea(..), _) => {
                let name = "Suggested Albums".into();
                (self.known_ideas(), Show::Albums(Kind::Album), name)
            }
            (Part::Faulty(_) | Part::Ideas(_), _) => {
                let show = match scope.show {
                    Show::Photos => all,
                    show => show,
                };
                (scope.part.clone(), show, self.suggesting.about.clone())
            }
            (part, Show::Event(_)) => (part, all, photos.into()),
            (Part::Among(among), _) => {
                let show = match among.show {
                    Show::Photos => all,
                    show => show,
                };
                (among.part.clone(), show, photos.into())
            }
            (Part::Album(_) | Part::Thing(_), _) => {
                let kind = self.browsing.from.unwrap_or_default();
                (Part::All, Show::Albums(kind), names(kind).1.into())
            }
            (Part::All, Show::Albums(_)) => (Part::All, all, photos.into()),
            (Part::All, _) => return None,
            _ => (Part::All, all, photos.into()),
        };
        Some(((source, part, show), name))
    }

    /// Forgets where they came from, once they're somewhere else.
    pub fn tidy_trail(&mut self) {
        let shown = self.library.shown();
        let trail = &mut self.browsing.trail;
        while trail.last().is_some_and(|step| step.to != shown) {
            trail.pop();
        }
    }

    /// Goes one step back. Returns whether there was somewhere to go.
    pub fn go_out(&mut self, cx: &mut Context<Self>) -> bool {
        let way = self.way_out();
        let found = way.is_some();
        if let Some(((source, part, show), _)) = way {
            // The photo that they went after is still the one to look at.
            let shown = self.library.shown();
            let step = self.browsing.trail.pop_if(|step| step.to == shown);
            let (photo, view) = step.map_or((None, None), |step| (step.photo, step.view));
            let photo = photo.map(|photo| (photo, Arrival::Back));
            self.awaited = photo.or(self.awaited);
            let view = view.unwrap_or(self.arrangement);
            self.show_list((source, part, show), view, cx);
        }
        found
    }

    /// What can be looked through in a cloud library, in all of them, or in those
    /// that are part of the library. It's below its name.
    pub fn parts(&self, id: Option<i64>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let source = self.status.sources.iter().find(|s| Some(s.id) == id);
        let contents = match source {
            Some(source) => source.contents,
            None => self.all_contents(id.is_none()),
        };
        let albums = Kind::ALL.map(|kind| {
            let how_many = contents.albums[kind as usize];
            (names(kind).1, how_many, Part::All, Show::Albums(kind))
        });
        let photos = self.arrangement.show();
        let mut all = vec![
            ("Favorites", contents.favorites, Part::Favorites, photos),
            ("Videos", contents.videos, Part::Videos, photos),
        ];
        all.extend(albums);
        // Pica looks for those by itself.
        let looks = source.is_none() && !self.status.sources.is_empty();
        let own = |show: &Show| looks && matches!(show, Show::Albums(Kind::Person | Kind::Thing));
        let locked = !self.lock.is_open();
        if self.has(Setting::Hidden) {
            all.push(("Hidden", contents.hidden, Part::Hidden, photos));
        }
        all.push(("Shared", contents.shared, Part::Shared, photos));
        // Each service has a trash of its own.
        if source.is_some() {
            all.push(("Trash", contents.trashed, Part::Trash, photos));
        }
        let (now, inside) = (self.library.shown(), self.browsing.from);
        let is_open = |part: &Part, show: Show| match (&now.1, show) {
            _ if now.0 != id => false,
            (Part::Album(_) | Part::Thing(_), Show::Albums(kind)) => {
                inside.unwrap_or_default() == kind
            }
            (part_now, Show::Albums(_)) => part_now == part && now.2 == show,
            (part_now, _) => part_now == part,
        };
        all.into_iter()
            .filter(|(_, count, _, show)| *count > 0 || own(show))
            .map(|(name, count, part, show)| {
                let open = is_open(&part, show);
                div()
                    .id((name, id.unwrap_or(-1) as u64))
                    .ml(px(12.0))
                    .h(px(22.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_color(rgb(if open { 0xffffff } else { 0xb0b0b0 }))
                    .when(open, |row| row.bg(rgb(BORDER)))
                    .when(!open, |row| row.hover(|s| s.bg(rgb(HOVER))))
                    .child(div().flex_1().child(name))
                    // Several libraries can have the same photo.
                    .when(part == Part::Hidden && locked, |row| {
                        row.child(div().text_color(rgb(SECONDARY)).child("Locked"))
                    })
                    .when(
                        source.is_some() && (part != Part::Hidden || !locked),
                        |row| {
                            let count = crate::text::thousands(count);
                            row.child(div().text_color(rgb(SECONDARY)).child(count))
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| match part {
                        Part::Hidden => this.show_hidden(id, cx),
                        _ => this.show_part_of(id, part.clone(), show, cx),
                    }))
            })
            .collect()
    }

    /// Shows or hides the list of what's in a source.
    pub fn fold(&mut self, source: i64, cx: &mut Context<Self>) {
        if !self.browsing.unfolded.remove(&source) {
            self.browsing.unfolded.insert(source);
        }
        cx.notify();
    }

    /// What all cloud libraries have, or only those that are part of the library.
    fn all_contents(&self, kept: bool) -> Contents {
        let mut all = Contents::default();
        // Those of Pica itself have photos from anywhere in them.
        all.albums[Kind::Album as usize] = self.status.albums;
        for source in self.status.sources.iter().filter(|s| s.kept || !kept) {
            all.favorites += source.contents.favorites;
            all.hidden += source.contents.hidden;
            all.shared += source.contents.shared;
            all.videos += source.contents.videos;
            for (all, own) in all.albums.iter_mut().zip(source.contents.albums) {
                *all += own;
            }
        }
        all
    }

    pub fn start_search(&mut self, cx: &mut Context<Self>) {
        let words = match self.library.shown().1 {
            Part::Found(found) => found.words.clone(),
            _ => String::new(),
        };
        self.start_typing(Field::Search, words, cx);
        self.browsing.before = Some(self.library.shown());
        // The first time takes longer, but not as long as typing a word does.
        let find = self.library.name_finder();
        cx.background_spawn(async move { find(None, "") }).detach();
    }

    /// Shows what's called like that while somebody types. The rest comes once they're
    /// done.
    pub fn search_typed(&mut self, cx: &mut Context<Self>) {
        let typing = self.editing.typing.as_ref();
        let Some(typing) = typing.filter(|typing| typing.what == Field::Search) else {
            return;
        };
        let words = typing.text.trim().to_owned();
        self.browsing.searching = None;
        if words.is_empty() {
            self.browsing.typed = None;
            return self.take_back_search(cx);
        }
        let find = self.library.name_finder();
        let source = self.library.shown().0;
        let found = cx.background_spawn(async move { find(source, &words) });
        // The one before is forgotten.
        self.browsing.typed = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.browsing.typed = None;
                match found {
                    Ok(found) if this.library.shown().0 == source => this.go_to_found(found, cx),
                    Ok(_) => {}
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
            });
        }));
    }

    /// Shows what was there before somebody typed what to look for.
    pub fn take_back_search(&mut self, cx: &mut Context<Self>) {
        self.browsing.typed = None;
        let shown = self.library.shown();
        let Some(before) = self.browsing.before.clone() else {
            return;
        };
        let typed = matches!(&shown.1, Part::Found(found) if found.quick);
        if !typed || before == shown {
            return;
        }
        if let Some(hop) = self.browsing.trail.pop_if(|hop| hop.to == shown)
            && let Part::Found(_) = before.1
        {
            let to = before.clone();
            self.browsing.trail.push(Hop { to, ..hop });
        }
        self.show_part_of(before.0, before.1, before.2, cx);
    }

    /// Goes from where the user is to what a search has found.
    fn go_to_found(&mut self, found: Found, cx: &mut Context<Self>) {
        let shown = self.library.shown();
        let to = (shown.0, Part::Found(Arc::new(found)), Show::Photos);
        let hop = self.browsing.trail.last_mut();
        match (&shown.1, hop.filter(|hop| hop.to == shown)) {
            // From one search to the next, the way back leads out of both.
            (Part::Found(_), Some(hop)) => hop.to = to.clone(),
            (Part::Found(_), None) => {}
            _ => {
                let name = self.heading().0;
                self.browsing.trail.push(Hop {
                    from: shown,
                    name,
                    photo: None,
                    to: to.clone(),
                    view: None,
                });
            }
        }
        self.library.show_only(to.0, to.1, to.2);
        cx.notify();
    }

    /// Finds photos in what's shown now. Without words, shows all of it again.
    pub fn search(&mut self, words: &str, cx: &mut Context<Self>) {
        let words = words.trim().to_owned();
        self.browsing.typed = None;
        let (source, part, _) = self.library.shown();
        if words.is_empty() {
            if let Part::Found(_) = part {
                self.go_out(cx);
            }
            return;
        }
        let search = self.library.searcher();
        let (send, mut come) = mpsc::unbounded();
        let all = cx.background_spawn(async move {
            search(source, &words, &mut |found| Ok(send.unbounded_send(found)?))
        });
        let from = (source, part);
        self.browsing.searching = Some(cx.spawn(async move |this, cx| {
            while let Some(found) = come.next().await {
                let shown = this.update(cx, |this, cx| this.show_found(&from, found, cx));
                if !shown.unwrap_or(false) {
                    return;
                }
            }
            let found = all.await;
            let _ = this.update(cx, |this, cx| {
                this.browsing.searching = None;
                match found {
                    Ok(found) => {
                        if let Some(trouble) = &found.trouble {
                            this.say(trouble.clone(), cx);
                        }
                        this.show_found(&from, found, cx);
                    }
                    Err(error) => {
                        this.say(format!("{error:#}"), cx);
                        // There won't be more.
                        if let Part::Found(found) = this.library.shown().1 {
                            let found = Found {
                                quick: false,
                                asking: None,
                                ..Arc::unwrap_or_clone(found)
                            };
                            this.turn_to(Part::Found(Arc::new(found)));
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Shows what a search has found so far, which began when `from` was shown. Returns
    /// whether the user still wants to know.
    fn show_found(
        &mut self,
        from: &(Option<i64>, Part),
        found: Found,
        cx: &mut Context<Self>,
    ) -> bool {
        let (source, part, _) = self.library.shown();
        let before = match &part {
            // After coming back to a search, it begins once more.
            Part::Found(before) if source == from.0 && before.is_same_search(&found) => {
                Some(before.clone())
            }
            _ if (source, &part) == (from.0, &from.1) => None,
            _ => {
                self.browsing.searching = None;
                return false;
            }
        };
        let fewest = before.as_ref().map_or(0, |before| before.photos.len());
        let is_news = before.as_ref().is_some_and(|before| before.quick);
        if found.is_all() || is_news || found.photos.len() > fewest {
            match before {
                Some(_) => self.turn_to(Part::Found(Arc::new(found))),
                None => self.go_to_found(found, cx),
            }
            cx.notify();
        }
        true
    }

    /// Asks for what a search was still waiting for when the user left it, once they're
    /// back, or for the rest when they've typed what they look for.
    pub fn go_on_searching(&mut self, cx: &mut Context<Self>) {
        let typing = self.editing.typing.as_ref();
        if self.browsing.searching.is_none()
            && !typing.is_some_and(|typing| typing.what == Field::Search)
            && let Part::Found(found) = self.library.shown().1
            && !found.is_all()
        {
            self.search(&found.words, cx);
        }
    }

    /// Says that there's nothing, or how there could be.
    pub fn nothing_found(&self, found: &Found) -> &'static str {
        let is_here = |source: &Source| match self.view.source {
            None => source.kept,
            Some(EVERYTHING) => true,
            Some(id) => source.id == id,
        };
        let mut sources = self.status.sources.iter().filter(|source| is_here(source));
        let can_ask = sources.any(|source| source.online && source.can_search);
        let can_look = self.status.model(Model::Sight) == Readiness::Ready;
        match found.quick && (can_ask || can_look) {
            true => "Nothing is called that. Enter looks for it in the photos",
            false => "Nothing found",
        }
    }

    /// Whether there's nothing yet of what somebody looks for.
    #[cfg(feature = "shot")]
    pub fn is_searching(&self) -> bool {
        let has_some = matches!(&self.view.part, Part::Found(found) if found.asking.is_some());
        let waits = self.browsing.typed.is_some() || self.browsing.finding.is_some();
        waits || self.browsing.searching.is_some() && !has_some
    }

    /// Where words to look for are typed.
    pub fn search_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let typing = self.editing.typing.as_ref();
        let typing = typing.filter(|typing| typing.what == Field::Search);
        let found = match self.library.shown().1 {
            Part::Found(found) if found.like.is_none() => Some(found),
            _ => None,
        };
        let words = |text: String, fresh: bool| {
            div()
                .min_w_0()
                .truncate()
                .when(fresh && !text.is_empty(), |words| words.bg(rgb(0x1f4a75)))
                .child(SharedString::from(text))
        };
        let content: AnyElement = match (typing, &found) {
            (Some(typing), _) => div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .child(words(typing.text.clone(), typing.fresh))
                .when(!typing.fresh || typing.text.is_empty(), |field| {
                    field.child(caret())
                })
                .into_any_element(),
            _ if self.browsing.searching.is_some()
                && found.as_ref().is_none_or(|found| found.is_all()) =>
            {
                div()
                    .flex_1()
                    .text_color(rgb(SECONDARY))
                    .child("Searching…")
                    .into_any_element()
            }
            (None, Some(found)) => words(found.words.clone(), false)
                .flex_1()
                .into_any_element(),
            (None, None) => div()
                .flex_1()
                .text_color(rgb(SECONDARY))
                .child("Search")
                .into_any_element(),
        };
        div()
            .id("search")
            .h(px(26.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded_md()
            .bg(rgb(BACKGROUND))
            .border_1()
            .border_color(rgb(match typing {
                Some(_) => ACCENT,
                None => BORDER,
            }))
            .child(content)
            .when(typing.is_none() && found.is_some(), |field| {
                field.child(
                    div()
                        .id("forget")
                        .text_color(rgb(SECONDARY))
                        .hover(|s| s.text_color(rgb(0xffffff)))
                        .child("×")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.search("", cx);
                        })),
                )
            })
            .on_click(cx.listener(|this, _, _, cx| this.start_search(cx)))
    }

    pub fn toggle_places(&mut self, cx: &mut Context<Self>) {
        self.browsing.places = !self.browsing.places;
        cx.notify();
    }

    /// The drives and cloud libraries that photos can be in: the bit for each, its
    /// name, and whether it's in the cloud.
    pub fn places(&self) -> Vec<(u64, SharedString, bool)> {
        let mut places: Vec<(u64, SharedString, bool)> = Vec::new();
        for source in &self.status.sources {
            if places.iter().all(|(place, ..)| *place != source.place) {
                let name = source.drive.clone().into();
                places.push((source.place, name, source.service.is_some()));
            }
        }
        places.sort_by_key(|(.., cloud)| !cloud);
        places
    }

    /// Chooses where photos have to be, or not, to be shown.
    pub fn place_list(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let places = self.places();
        if !self.browsing.places {
            return None;
        }
        let filter = self.library.filter();
        let clouds = places.iter().filter(|place| place.2);
        let clouds = clouds.fold(0, |all, place| all | place.0);
        let drives = places.iter().filter(|place| !place.2);
        let drives = drives.fold(0, |all, place| all | place.0);
        let rows = places.iter().enumerate().map(|(row, (place, name, _))| {
            let place = *place;
            let choice = |at: usize, label: &'static str, inside: bool, outside: bool| {
                let on = (filter.inside & place != 0, filter.outside & place != 0);
                let on = on == (inside, outside);
                div()
                    .id(("place", row * 3 + at))
                    .px(px(8.0))
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .rounded_md()
                    .text_color(rgb(if on { 0xffffff } else { SECONDARY }))
                    .when(on && at > 0, |choice| choice.bg(rgb(ACCENT)))
                    .hover(|s| s.text_color(rgb(0xffffff)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_filter(cx, |filter| {
                            let with =
                                |all: u64, on: bool| all & !place | if on { place } else { 0 };
                            filter.inside = with(filter.inside, inside);
                            filter.outside = with(filter.outside, outside);
                        });
                    }))
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                .child(choice(0, "Any", false, false))
                .child(choice(1, "In", true, false))
                .child(choice(2, "Not in", false, true))
        });
        let only = |id: &'static str, label: &'static str, outside: u64| {
            let on = (filter.inside, filter.outside) == (0, outside);
            crate::dialog::chip(id, label, on).on_click(cx.listener(move |this, _, _, cx| {
                this.change_filter(cx, |filter| {
                    (filter.inside, filter.outside) = match on {
                        true => (0, 0),
                        false => (0, outside),
                    };
                });
            }))
        };
        Some(
            div()
                .absolute()
                .top(px(10.0))
                .right(px(10.0))
                .w(px(320.0))
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .rounded_lg()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .shadow_lg()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Show photos that are"),
                        )
                        .child(
                            div()
                                .id("close places")
                                .text_color(rgb(SECONDARY))
                                .hover(|s| s.text_color(rgb(0xffffff)))
                                .child("×")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_places(cx))),
                        ),
                )
                .children(rows)
                .when(clouds != 0 && drives != 0, |list| {
                    list.child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .gap_2()
                            .child(only("no cloud", "In no cloud", clouds))
                            .child(only("only cloud", "Only in the cloud", drives)),
                    )
                }),
        )
    }
}

/// Whether photos are shown by where they are.
pub fn by_place(filter: &Filter) -> bool {
    filter.inside | filter.outside != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn albums_are_counted() {
        assert_eq!(count(Kind::Person, 1), "1 person");
        assert_eq!(count(Kind::Album, 1200), "1,200 albums");
        assert_eq!(count(Kind::Person, 0), "0 people");
    }
}
