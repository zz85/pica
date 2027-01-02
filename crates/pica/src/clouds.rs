//! What the user can do to photos in cloud libraries: favorites, albums, the
//! trash, and adding more of them.
//!
//! All but uploads is about one cloud library: the one on screen, or the only one
//! there is while all of the library is on screen. What came of it is said once
//! the service has agreed, and can be undone. Albums can be in Pica, too, with
//! photos from anywhere in them.

use crate::{
    browse,
    dialog::{Dialog, chip, choices, typed},
    editing::{Field, Step},
    links, text,
    window::{ACCENT, HOVER, Pica, SECONDARY, button},
};
use gpui::{AppContext as _, Context, Div, SharedString, Task, div, prelude::*, px, rgb};
use pica_library::{
    About, Album, Can, Change, Did, Done, EVERYTHING, Kind, OWN, Part, Source, THINGS,
};
use std::time::Duration;

/// How long a photo has to stay selected before the service is asked about it.
const REST: Duration = Duration::from_millis(250);
/// Albums shown at once while choosing one.
const ALBUMS: usize = 8;

/// Photos on their way into an album, and the albums there are.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    photos: Vec<u32>,
    /// Where they can be. There's at least one.
    places: Vec<Place>,
    /// The place that's chosen.
    place: usize,
    /// The row that's chosen, of those that fit what is typed.
    at: usize,
    /// Whether the album was suggested. Then that's settled.
    is_idea: bool,
}

/// Where albums are: a cloud library, or Pica itself.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    source: i64,
    name: SharedString,
    albums: Vec<Album>,
}

/// One row to choose.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row<'a> {
    Known(&'a Album),
    New(&'a str),
}

impl Choice {
    /// How many photos it's about.
    pub fn photos(&self) -> u32 {
        self.photos.len() as u32
    }

    fn albums(&self) -> &[Album] {
        &self.places[self.place].albums
    }

    /// The row for a new album called that, if there can be one.
    fn new_row(&self, words: &str) -> usize {
        let rows = self.rows(words);
        let new = rows.iter().position(|row| matches!(row, Row::New(_)));
        new.unwrap_or(0)
    }

    /// Albums with these words in their name, and a new one if none is called that.
    fn rows<'a>(&'a self, words: &'a str) -> Vec<Row<'a>> {
        let words = words.trim();
        let wanted = words.to_lowercase();
        let known = self.albums().iter();
        let known = known.filter(|album| album.name.to_lowercase().contains(&wanted));
        let mut rows: Vec<Row> = known.map(Row::Known).collect();
        let same = self.albums().iter();
        let mut same = same.filter(|album| album.name.to_lowercase() == wanted);
        if !words.is_empty() && same.next().is_none() {
            rows.push(Row::New(words));
        }
        rows
    }
}

/// What a service said about a photo, or will.
pub struct Seen {
    photo: u32,
    about: Option<About>,
    /// Until there's an answer.
    pub asking: Option<Task<()>>,
}

/// Whether a source lets the user do something.
fn allows(can: &Can, change: &Change) -> bool {
    match change {
        Change::Favorite(_) => can.favorite,
        Change::Hidden(_) => can.hide,
        Change::Trashed(_) => can.trash,
        Change::Album { inside: true, .. } => can.add,
        Change::Album { inside: false, .. } => can.remove,
    }
}

fn into_album() -> Change {
    Change::Album {
        id: String::new(),
        inside: true,
    }
}

impl Pica {
    /// The cloud library on screen.
    pub fn cloud(&self) -> Option<&Source> {
        self.source().filter(|source| source.service.is_some())
    }

    /// The cloud library that a change would be about.
    pub fn cloud_for(&self, change: &Change) -> Option<&Source> {
        // Nothing should leave a library that isn't even on screen.
        let combined = matches!(self.view.source, None | Some(EVERYTHING));
        if !combined || matches!(change, Change::Trashed(_)) {
            return self.cloud();
        }
        let mut clouds = self.status.sources.iter().filter(|s| s.connects);
        clouds.next().filter(|_| clouds.next().is_none())
    }

    pub fn cloud_allows(&self, change: &Change) -> bool {
        let mut cloud = self.cloud_for(change).into_iter();
        cloud.any(|source| allows(&source.can, change))
    }

    /// The cloud library and the photos that a command is about. If there are
    /// none, says why.
    fn in_cloud(&mut self, change: &Change, cx: &mut Context<Self>) -> Option<(i64, Vec<u32>)> {
        let words = match self.cloud_for(change) {
            None => "Open a cloud library first".into(),
            Some(source) if !source.online => format!("{} can't be reached now", source.drive),
            Some(source) if !allows(&source.can, change) => {
                format!("{} has no way to do that", source.drive)
            }
            Some(source) => {
                let photos = self.targets();
                return (!photos.is_empty()).then_some((source.id, photos));
            }
        };
        self.say(words, cx);
        None
    }

    /// Does something to the selected photos, or the opposite if all of them are
    /// like that already.
    pub fn toggle_online(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some((source, photos)) = self.in_cloud(&change, cx) else {
            return;
        };
        let already = self.library.already();
        let asked = cx.background_spawn(async move {
            let is = already(source, &change, &photos).unwrap_or(false);
            (if is { change.opposite() } else { change }, photos)
        });
        cx.spawn(async move |this, cx| {
            let (change, photos) = asked.await;
            let _ = this.update(cx, |this, _| this.library.change(source, change, photos));
        })
        .detach();
    }

    /// Takes the selected photos out of the album on screen. Anywhere else, moves
    /// them to the service's trash.
    pub fn discard(&mut self, cx: &mut Context<Self>) {
        if self.discard_people(cx) || self.discard_albums(cx) {
            return;
        }
        let nothing = self.stage.borrow().grid.selection.count() == 0;
        let album = match self.view.part {
            Part::Ideas(_) => return self.decline_ideas(cx),
            Part::Idea(..) if nothing && self.current().is_none() => {
                return self.decline_ideas(cx);
            }
            // They only leave the tray, whatever is selected.
            Part::Tray(_) => return self.take_out_of_tray(self.targets(), cx),
            Part::Trash => return self.say("In the trash already. ⇧⌫ puts it back", cx),
            Part::Album(album) => album,
            _ => {
                let trash = Change::Trashed(true);
                if let Some((source, photos)) = self.in_cloud(&trash, cx) {
                    self.library.change(source, trash, photos);
                }
                return;
            }
        };
        let photos = self.targets();
        if photos.is_empty() {
            if self.view.own.contains(&album) {
                self.say(
                    "Select photos to take them out. ⌫ on the page of albums removes the album",
                    cx,
                );
            }
            return;
        }
        let albums = self.library.albums();
        let cloud = self.cloud().map(|source| source.id);
        let asked = cx.background_spawn(async move {
            for source in [OWN].into_iter().chain(cloud) {
                let mut albums = albums(source)?.into_iter();
                if let Some(album) = albums.find(|own| own.id == album) {
                    return Ok(Some((source, album.node)));
                }
            }
            // People and places are none of the user's albums.
            anyhow::Ok(None)
        });
        cx.spawn(async move |this, cx| {
            let album = asked.await;
            let _ = this.update(cx, |this, cx| {
                let (source, change) = match album {
                    Ok(Some((OWN, id))) => (Some(OWN), Change::Album { id, inside: false }),
                    Ok(Some((_, id))) => (None, Change::Album { id, inside: false }),
                    Ok(None) => (None, Change::Trashed(true)),
                    Err(error) => return this.say(format!("{error:#}"), cx),
                };
                let source = source.or_else(|| this.in_cloud(&change, cx).map(|cloud| cloud.0));
                if let Some(source) = source {
                    this.library.change(source, change, photos);
                }
            });
        })
        .detach();
    }

    /// Takes the selected photos out of the service's trash.
    pub fn recover(&mut self, cx: &mut Context<Self>) {
        let back = Change::Trashed(false);
        if self.view.part != Part::Trash {
            self.say(
                "Only photos in the trash of a cloud library can go back",
                cx,
            );
        } else if let Some((source, photos)) = self.in_cloud(&back, cx) {
            self.library.change(source, back, photos);
        }
    }

    /// Asks which album the selected photos should go to.
    pub fn ask_album(&mut self, cx: &mut Context<Self>) {
        let photos = self.targets();
        if !photos.is_empty() {
            self.choose_album(photos, None, cx);
        } else {
            self.save_idea(cx);
        }
    }

    /// Asks which album some photos should go to, or what to call the new one that
    /// was suggested for them.
    pub fn choose_album(&mut self, photos: Vec<u32>, idea: Option<String>, cx: &mut Context<Self>) {
        let cloud = self.cloud_for(&into_album());
        let cloud = cloud.filter(|s| s.online && allows(&s.can, &into_album()));
        let mut places: Vec<(i64, SharedString)> = Vec::new();
        places.extend(cloud.map(|source| (source.id, source.drive.clone().into())));
        places.push((OWN, "Pica".into()));
        // What's suggested for the whole library is rarely all in one cloud.
        let place = match self.cloud() {
            None if idea.is_some() => places.len() - 1,
            _ => 0,
        };
        let albums = self.library.albums();
        let places = cx.background_spawn(async move {
            let places = places.into_iter().map(|(source, name)| {
                let albums = albums(source)?;
                anyhow::Ok(Place {
                    source,
                    name,
                    albums,
                })
            });
            places.collect::<anyhow::Result<Vec<_>>>()
        });
        cx.spawn(async move |this, cx| {
            let places = places.await;
            let _ = this.update(cx, |this, cx| {
                let places = match places {
                    Ok(places) => places,
                    Err(error) => return this.say(format!("{error:#}"), cx),
                };
                if this.dialog.is_none() && this.editing.typing.is_none() {
                    let is_idea = idea.is_some();
                    let words = idea.unwrap_or_default();
                    let mut choice = Choice {
                        photos,
                        places,
                        place,
                        at: 0,
                        is_idea,
                    };
                    choice.at = choice.new_row(&words);
                    this.dialog = Some(Dialog::Album(choice));
                    this.start_typing(Field::Album, words, cx);
                }
            });
        })
        .detach();
    }

    /// Chooses where the album is.
    fn set_album_place(&mut self, place: usize, cx: &mut Context<Self>) {
        let words = self.editing.typing.as_ref();
        let words = words.map_or(String::new(), |typing| typing.text.clone());
        if let Some(Dialog::Album(choice)) = &mut self.dialog {
            choice.place = place % choice.places.len();
            choice.at = match choice.is_idea {
                true => choice.new_row(&words),
                false => 0,
            };
        }
        cx.notify();
    }

    pub fn next_album_place(&mut self, cx: &mut Context<Self>) {
        if let Some(Dialog::Album(choice)) = &self.dialog {
            self.set_album_place(choice.place + 1, cx);
        }
    }

    /// Goes up or down the list of albums.
    pub fn step_album(&mut self, by: isize) {
        let words = self.editing.typing.as_ref();
        let words = words.map_or(String::new(), |typing| typing.text.clone());
        if let Some(Dialog::Album(choice)) = &mut self.dialog {
            let last = choice.rows(&words).len().saturating_sub(1);
            choice.at = choice.at.saturating_add_signed(by).min(last);
        }
    }

    /// The first album that fits is the chosen one after every key.
    pub fn album_typed(&mut self) {
        if let Some(Dialog::Album(choice)) = &mut self.dialog {
            choice.at = 0;
        }
    }

    /// Puts photos into the chosen album.
    pub fn add_to_album(&mut self, choice: Choice, words: &str, cx: &mut Context<Self>) {
        let photos = choice.photos.clone();
        let source = choice.places[choice.place].source;
        let rows = choice.rows(words);
        let row = rows.get(choice.at);
        if row.is_some() && choice.is_idea {
            self.deselect(cx);
            self.go_out(cx);
        }
        match row {
            Some(Row::Known(album)) => {
                let inside = Change::Album {
                    id: album.node.clone(),
                    inside: true,
                };
                self.library.change(source, inside, photos);
            }
            Some(Row::New(name)) => self.library.new_album(source, name, photos),
            None => {}
        }
    }

    pub fn album_choices(&self, choice: &Choice, cx: &mut Context<Self>) -> Div {
        let typing = self.editing.typing.as_ref();
        let words = typing.map_or("", |typing| &typing.text);
        let rows = choice.rows(words);
        let first = choice.at.saturating_sub(ALBUMS - 1);
        let shown = rows.iter().enumerate().skip(first).take(ALBUMS);
        let shown = shown.map(|(at, row)| {
            let chosen = at == choice.at;
            let (name, count): (SharedString, _) = match row {
                Row::Known(album) => (album.name.clone().into(), Some(album.photos)),
                Row::New(name) => (format!("New album “{name}”").into(), None),
            };
            div()
                .id(("album", at))
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .when(chosen, |row| row.bg(rgb(ACCENT)))
                .when(!chosen, |row| row.hover(|s| s.bg(rgb(HOVER))))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .children(count.map(|count| {
                    div()
                        .text_color(rgb(if chosen { 0xffffff } else { SECONDARY }))
                        .child(text::thousands(count))
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Dialog::Album(choice)) = &mut this.dialog {
                        choice.at = at;
                    }
                    this.accept(cx);
                }))
        });
        let more = rows.len().saturating_sub(first + ALBUMS);
        let hint = match rows.is_empty() {
            true => Some("There are no albums yet. Type a name for a new one".into()),
            false => (more > 0).then(|| format!("{} more", text::thousands(more as u32))),
        };
        let places = choice.places.iter().enumerate().map(|(at, place)| {
            chip(("place", at), place.name.clone(), at == choice.place)
                .on_click(cx.listener(move |this, _, _, cx| this.set_album_place(at, cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(choice.places.len() > 1, |list| list.child(choices(places)))
            .child(typed(typing))
            .child(div().flex().flex_col().children(shown))
            .children(hint.map(|hint: String| div().text_color(rgb(SECONDARY)).child(hint)))
    }

    /// Cloud libraries that the photos on screen could go to.
    pub fn upload_targets(&self) -> Vec<(i64, SharedString)> {
        let sources = self.status.sources.iter();
        let sources = sources.filter(|s| s.can.upload && Some(s.id) != self.view.source);
        sources.map(|s| (s.id, s.drive.clone().into())).collect()
    }

    /// Asks whether the originals of the selected photos should go to a cloud
    /// library, and to which.
    pub fn ask_upload(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        if let Some(&(source, _)) = self.upload_targets().first() {
            if !self.targets().is_empty() {
                self.dialog = Some(Dialog::Upload(source));
                cx.notify();
            }
            return;
        }
        let words = match self.cloud() {
            Some(source) if source.can.upload => format!("These are in {} already", source.drive),
            _ => "There's no cloud library to send photos to".into(),
        };
        self.say(words, cx);
    }

    pub fn upload_choices(&self, chosen: i64, cx: &mut Context<Self>) -> Div {
        let targets = self.upload_targets();
        let choice = |(source, name): (i64, SharedString)| {
            chip(("upload to", source as u64), name, source == chosen).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.dialog = Some(Dialog::Upload(source));
                    cx.notify();
                },
            ))
        };
        let words = |words: &'static str| div().text_color(rgb(SECONDARY)).child(words);
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(choices(targets.into_iter().map(choice)))
            .child(words(
                "The originals, without your edits. What's there already isn't sent again.",
            ))
            .child(words("You can undo this."))
    }

    /// Says what was done to photos or albums, and remembers how to undo it.
    pub fn cloud_did(&mut self, done: Done, cx: &mut Context<Self>) {
        let in_cloud = |change: Change| {
            let mut sources = self.status.sources.iter();
            let source = sources.find(|source| source.id == done.source);
            let back = source.is_some_and(|s| allows(&s.can, &change.opposite()));
            let back = (back || done.source == OWN) && !done.photos.is_empty();
            back.then(|| Step::Cloud {
                source: done.source,
                change,
                photos: done.photos.clone(),
            })
        };
        let step = match done.did.clone() {
            Did::Change(change, _) => in_cloud(change),
            // Undoing that moves it to the trash, and doing it again takes it out of
            // there.
            Did::Upload { .. } => in_cloud(Change::Trashed(false)),
            Did::Shared(link, _) => Some(Step::Shared {
                source: done.source,
                links: vec![link],
                on: true,
            }),
            Did::SetShared { links, on } => (!links.is_empty()).then_some(Step::Shared {
                source: done.source,
                links,
                on,
            }),
            Did::Renamed { album, before, now } => Some(Step::Renamed { album, before, now }),
            Did::Removed { albums, .. } => Some(Step::Removed(albums)),
        };
        let step = step.filter(|_| !done.again);
        match trouble(&done) {
            Some(words) => self.library.warn(words),
            None => {
                let mut words = told(&done, step.is_some());
                if let Did::Shared(_, link) = &done.did {
                    let copied = self.copy_new(link, done.photos.len() as u32, cx);
                    words = format!("{copied}. {words}");
                }
                self.say(words, cx);
            }
        }
        if let Some(step) = step {
            self.editing.history.push(step);
        }
        // What was found out about the photo may have changed.
        self.browsing.seen = None;
        self.suggesting.is_stale = true;
    }

    /// Asks the service what it sees in a photo, if that's on show.
    pub fn observe(&mut self, photo: u32, cx: &mut Context<Self>) {
        let seen = self.browsing.seen.as_ref();
        if seen.is_some_and(|seen| seen.photo == photo) {
            return;
        }
        let ask = self.library.observer();
        let rest = cx.background_executor().timer(REST);
        let asking = cx.spawn(async move |this, cx| {
            // Dropped, and so never asked, if another photo is selected meanwhile.
            rest.await;
            let asked = cx.background_spawn(async move { ask(photo) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(seen) = &mut this.browsing.seen {
                    seen.asking = None;
                    seen.about = asked.ok().flatten();
                    cx.notify();
                }
            });
        });
        self.browsing.seen = Some(Seen {
            photo,
            about: None,
            asking: Some(asking),
        });
    }

    /// Who and what a service sees in a photo. A click looks for more of that.
    /// `known` is what Pica sees in it by itself.
    pub fn observations(&self, photo: u32, known: &[u8], cx: &mut Context<Self>) -> Option<Div> {
        let seen = self.browsing.seen.as_ref();
        let about = seen.filter(|seen| seen.photo == photo)?.about.as_ref()?;
        let is_new = |name: &&String| {
            let mut known = known.iter().map(|thing| THINGS[usize::from(*thing)].name);
            !known.any(|known| known.eq_ignore_ascii_case(name))
        };
        let things = about.things.iter().filter(is_new);
        let names = about.people.iter().chain(things);
        let names = names.enumerate().map(|(at, name)| {
            let words = name.clone();
            button(("seen", at), name.clone()).on_click(cx.listener(move |this, _, _, cx| {
                if this.current().is_some() {
                    this.close_photo(cx);
                }
                this.search(&words, cx);
            }))
        });
        let names: Vec<_> = names.collect();
        if names.is_empty() && about.place.is_none() {
            return None;
        }
        let place = about.place.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(place.map(|place| div().text_color(rgb(0xb0b0b0)).child(place)))
                .when(!names.is_empty(), |list| list.child(choices(names))),
        )
    }
}

/// "3 photos are" or "1 photo is".
fn are(count: u32) -> String {
    let is = if count == 1 { "is" } else { "are" };
    format!("{} {is}", text::photos(count))
}

/// What a service did, in a few words. `back` if it can be undone.
fn told(done: &Done, back: bool) -> String {
    let (count, name) = (done.photos.len() as u32, &done.name);
    let photos = text::photos(count);
    let them = if count == 1 { "it" } else { "them" };
    let (words, undo) = match &done.did {
        Did::Change(Change::Album { inside: true, .. }, album) if count == 0 => {
            let album = album.as_deref().unwrap_or("The album");
            return format!("“{album}” has them already");
        }
        Did::Change(..) if count == 0 => return "Nothing changed".into(),
        Did::Change(Change::Favorite(on), _) => {
            let now = if *on { "now" } else { "no longer" };
            let what = if count == 1 {
                "a favorite"
            } else {
                "favorites"
            };
            (
                format!("{} {now} {what} in {name}", are(count)),
                "undoes that",
            )
        }
        Did::Change(Change::Hidden(true), _) => (
            format!("{} hidden in {name} now", are(count)),
            "shows them again",
        ),
        Did::Change(Change::Hidden(false), _) => (
            format!("{} no longer hidden in {name}", are(count)),
            "undoes that",
        ),
        Did::Change(Change::Trashed(true), _) => (
            format!("{photos} moved to the trash of {name}"),
            "puts them back",
        ),
        Did::Change(Change::Trashed(false), _) => {
            (format!("{} back in {name}", are(count)), "undoes that")
        }
        Did::Change(Change::Album { inside, .. }, album) => {
            let how = if *inside { "added to" } else { "taken out of" };
            let album = album.as_deref().unwrap_or("the album");
            (format!("{photos} {how} “{album}”"), "undoes that")
        }
        Did::Upload {
            there,
            without_clip,
        } => {
            let mut words = match (count, *there) {
                (0, 1) => return format!("{name} has this photo already"),
                (0, _) => return format!("{name} has all of these already"),
                (_, 0) => format!("{photos} uploaded to {name}"),
                (_, there) => format!(
                    "{photos} uploaded to {name}, which had {} already",
                    text::thousands(there)
                ),
            };
            if *without_clip > 0 {
                let clips = text::thousands(*without_clip);
                words += &format!(". {clips} went without the moving part");
            }
            (words, "moves them to its trash")
        }
        // Whether it's on the clipboard is said before that.
        Did::Shared(..) => return "⌘Z stops that".into(),
        Did::SetShared { links, on } => {
            let (words, undo) = links::stopped_told(links.len(), *on);
            return if back {
                format!("{words}. ⌘Z {undo}")
            } else {
                words
            };
        }
        Did::Renamed { now, .. } => (format!("It's called “{now}” now"), "undoes that"),
        Did::Removed { names, gone, .. } => {
            let (what, are, undo) = match &names[..] {
                [name] => (format!("“{name}”"), "is", "brings it back"),
                _ => {
                    let count = browse::count(Kind::Album, names.len() as u32);
                    (count, "are", "brings them back")
                }
            };
            let words = match gone {
                true => format!("{what} {are} removed, but not the photos"),
                false => format!("{what} {are} back"),
            };
            (words, undo)
        }
    };
    match back {
        true => format!("{words}. ⌘Z {}", undo.replace("them", them)),
        false => words,
    }
}

/// What the user should know if some photos aren't as they wanted.
fn trouble(done: &Done) -> Option<String> {
    let error = done.error.as_deref().unwrap_or("something went wrong");
    let all = done.failed + done.photos.len() as u32;
    if let Did::SetShared { on, .. } = done.did {
        let still = if on {
            "Not shared again"
        } else {
            "Still shared"
        };
        return (done.failed > 0).then(|| format!("{still}: {error}"));
    }
    let what = match done.did {
        Did::Upload { .. } => "uploaded",
        _ => "changed",
    };
    (done.failed > 0).then(|| {
        let failed = text::thousands(done.failed);
        let all = text::photos(all.max(done.failed));
        let have = if done.failed == 1 {
            "wasn't"
        } else {
            "weren't"
        };
        format!("{failed} of {all} {have} {what} in {}: {error}", done.name)
    })
}

impl Pica {
    /// How far reading the list of a cloud library is, if that's going on.
    pub fn listing(&self, source: &Source) -> Option<String> {
        let photos = *self.status.listing.get(&source.id)?;
        let far = (photos > 0).then(|| format!(" {} so far", text::photos(photos)));
        Some(format!("Reading the list…{}", far.unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pica_library::Kind;

    fn done(did: Did, photos: u32, failed: u32) -> Done {
        Done {
            source: 1,
            name: "Amazon Photos".into(),
            did,
            again: false,
            photos: (0..photos).collect(),
            failed,
            error: (failed > 0).then(|| "it is asleep".into()),
        }
    }

    #[test]
    fn what_happened_reads_well() {
        let told = |did: Did, photos: u32| told(&done(did, photos, 0), true);
        let change = |change| Did::Change(change, Some("Lisbon".into()));
        assert_eq!(
            told(change(Change::Favorite(true)), 1),
            "1 photo is now a favorite in Amazon Photos. ⌘Z undoes that"
        );
        assert_eq!(
            told(change(Change::Favorite(false)), 2),
            "2 photos are no longer favorites in Amazon Photos. ⌘Z undoes that"
        );
        assert_eq!(
            told(change(Change::Trashed(true)), 1),
            "1 photo moved to the trash of Amazon Photos. ⌘Z puts it back"
        );
        let album = |inside| Change::Album {
            id: "x".into(),
            inside,
        };
        assert_eq!(
            told(change(album(true)), 1200),
            "1,200 photos added to “Lisbon”. ⌘Z undoes that"
        );
        assert_eq!(told(change(album(true)), 0), "“Lisbon” has them already");
        let upload = |there, without_clip| Did::Upload {
            there,
            without_clip,
        };
        assert_eq!(
            told(upload(3, 0), 0),
            "Amazon Photos has all of these already"
        );
        assert_eq!(
            told(upload(2, 1), 5),
            "5 photos uploaded to Amazon Photos, which had 2 already. \
             1 went without the moving part. ⌘Z moves them to its trash"
        );
        let stopped = |links: Vec<i64>, on| Did::SetShared { links, on };
        assert_eq!(
            told(stopped(vec![1], false), 1),
            "The link shows nothing any more. ⌘Z has it work again"
        );
        assert_eq!(
            told(stopped(vec![1, 2], false), 3),
            "2 links show nothing any more. ⌘Z has them work again"
        );
        assert_eq!(
            super::told(&done(stopped(vec![1], true), 1, 0), false),
            "The link works again"
        );
        assert_eq!(
            super::told(&done(change(Change::Hidden(false)), 1, 0), false),
            "1 photo is no longer hidden in Amazon Photos"
        );
    }

    #[test]
    fn what_did_not_work_is_said_with_the_reason() {
        let change = Did::Change(Change::Favorite(true), None);
        assert_eq!(trouble(&done(change.clone(), 3, 0)), None);
        assert_eq!(
            trouble(&done(change, 3, 1)).unwrap(),
            "1 of 4 photos wasn't changed in Amazon Photos: it is asleep"
        );
        // Nobody should think that others can't see it any more.
        let stop = |on| Did::SetShared {
            links: Vec::new(),
            on,
        };
        assert_eq!(
            trouble(&done(stop(false), 0, 1)).unwrap(),
            "Still shared: it is asleep"
        );
        assert_eq!(
            trouble(&done(stop(true), 0, 1)).unwrap(),
            "Not shared again: it is asleep"
        );
    }

    #[test]
    fn albums_are_found_by_a_part_of_their_name() {
        let album = |id: i64, name: &str| Album {
            id,
            volume: 1,
            kind: Kind::Album,
            node: name.into(),
            name: name.into(),
            photos: 1,
            outdated: false,
        };
        let place = |source, albums| Place {
            source,
            name: "Somewhere".into(),
            albums,
        };
        let mut choice = Choice {
            photos: vec![1],
            places: vec![
                place(1, vec![album(1, "Lisbon"), album(2, "London 2024")]),
                place(OWN, Vec::new()),
            ],
            place: 0,
            at: 0,
            is_idea: false,
        };
        let names = |choice: &Choice, words: &str| -> Vec<String> {
            let rows = choice.rows(words).into_iter();
            rows.map(|row| match row {
                Row::Known(album) => album.name.clone(),
                Row::New(name) => format!("+{name}"),
            })
            .collect()
        };
        assert_eq!(names(&choice, ""), ["Lisbon", "London 2024"]);
        assert_eq!(names(&choice, "lon"), ["London 2024", "+lon"]);
        assert_eq!(names(&choice, " LISBON "), ["Lisbon"]);
        assert_eq!(names(&choice, "Porto"), ["+Porto"]);
        assert_eq!(choice.new_row("lon"), 1);
        assert_eq!(choice.new_row("Lisbon"), 0);
        choice.place = 1;
        assert_eq!(choice.rows("Lisbon"), [Row::New("Lisbon")]);
    }
}
