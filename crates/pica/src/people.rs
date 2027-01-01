//! Who's in the photos: the page of people, what they're called, and what to do about
//! mistakes.

use crate::{
    browse::{self, Arrival},
    dialog::{Dialog, typed},
    editing::{Field, Step},
    previews::image,
    settings::Setting,
    text,
    window::{ACCENT, BORDER, HOVER, Pica, SECONDARY, button, overlay},
};
use gpui::{
    AppContext as _, Context, Div, IntoElement, ObjectFit, RenderImage, SharedString, Stateful,
    Task, div, img, prelude::*, px, rgb,
};
use pica_library::{Before, Description, Guess, Kind, Model, Part, Place, Puzzle, Readiness, Say};
use pica_library::{Portrait, Show, Who};
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// How large faces are in the card about a photo, in points, and in the question who
/// that is.
const SMALL: f32 = 44.0;
const LARGE: f32 = 52.0;
/// How many people are shown at once in that question.
const GUESSES: usize = 7;

#[derive(Default)]
pub struct People {
    /// The faces that the card about a photo has pictures of, and those.
    of: Vec<(u32, Place)>,
    pictures: Vec<Option<Arc<RenderImage>>>,
    cutting: Option<Task<()>>,
    /// Finding out who somebody could be.
    asking: Option<Task<()>>,
    /// What the user has said that the library is still to hear, and how much that is.
    telling: Option<Task<()>>,
    untold: u32,
}

impl People {
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.cutting.is_some() || self.asking.is_some() || self.untold > 0
    }
}

/// The question who somebody is.
#[derive(Clone, Debug, PartialEq)]
pub struct Naming {
    puzzle: Puzzle,
    pictures: Vec<Option<Arc<RenderImage>>>,
    /// The row that's chosen, of those that fit what is typed.
    at: Option<usize>,
}

/// One row to choose.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row<'a> {
    Known(&'a Guess),
    New(&'a str),
}

impl Naming {
    fn new(puzzle: Puzzle, pictures: Vec<Option<Arc<RenderImage>>>) -> Self {
        let mut naming = Self {
            puzzle,
            pictures,
            at: None,
        };
        let name = naming.puzzle.name.clone();
        naming.typed(&name);
        naming
    }

    /// Those whose name has a word that begins like this, and somebody new if nobody is
    /// called that.
    fn rows<'a>(&'a self, words: &'a str) -> Vec<Row<'a>> {
        let words = words.trim();
        let wanted = words.to_lowercase();
        let fits = |guess: &&Guess| {
            let name = guess.name.to_lowercase();
            let mut words = name.match_indices(' ').map(|(at, _)| &name[at + 1..]);
            name.starts_with(&wanted) || words.any(|rest| rest.starts_with(&wanted))
        };
        let known = self.puzzle.guesses.iter().filter(fits);
        let mut rows: Vec<Row> = known.map(Row::Known).collect();
        let is_same = |guess: &Guess| guess.name.to_lowercase() == wanted;
        if !words.is_empty() && !self.puzzle.guesses.iter().any(is_same) {
            rows.push(Row::New(words));
        }
        rows
    }

    /// Chooses the first that fits. Without any words, only somebody who looks like it.
    fn typed(&mut self, words: &str) {
        let first = match self.rows(words).first() {
            Some(Row::Known(guess)) => guess.is_likely || !words.trim().is_empty(),
            Some(Row::New(_)) => true,
            None => false,
        };
        self.at = first.then_some(0);
    }

    /// Goes up or down the list.
    fn step(&mut self, by: isize, words: &str) {
        let last = self.rows(words).len().checked_sub(1);
        self.at = last.map(|last| match self.at {
            Some(at) => at.saturating_add_signed(by).min(last),
            None => 0,
        });
    }

    /// What the user says with the chosen row, how to put it to them, and whom that
    /// makes it, if it's somebody else that's known.
    fn say(&self, words: &str) -> Option<(Say, String, Option<i64>)> {
        let rows = self.rows(words);
        let who = self.puzzle.who.clone();
        let (say, name, into) = match rows.get(self.at?)? {
            Row::Known(guess) => {
                let say = match guess.person {
                    Some(person) => Say::Same(who, person),
                    None => Say::Name(who, guess.name.clone()),
                };
                (say, guess.name.clone(), guess.person)
            }
            Row::New(name) => (Say::Name(who, (*name).to_owned()), (*name).to_owned(), None),
        };
        Some((say, format!("That's {name}"), into))
    }

    fn title(&self) -> &'static str {
        match &self.puzzle.who {
            Who::People(people) if people.len() > 1 => "Who are they, all of them?",
            _ => "Who is this?",
        }
    }
}

impl Pica {
    /// Whether the page of people is shown.
    fn is_people_page(&self) -> bool {
        self.albums_shown() == Some(Kind::Person)
    }

    /// The person whose photos are shown, if Pica has found them itself.
    pub fn person_shown(&self) -> Option<i64> {
        match self.view.part {
            Part::Album(album) => Some(album).filter(|album| self.view.people.contains(album)),
            _ => None,
        }
    }

    /// The same, if the user can only mean them, and none of the photos.
    fn person_meant(&self) -> Option<i64> {
        let nothing = self.stage.borrow().grid.selection.count() == 0;
        let person = self.person_shown();
        person.filter(|_| nothing && self.current().is_none())
    }

    pub fn show_people(&mut self, cx: &mut Context<Self>) {
        let source = self.library.shown().0;
        self.show_part_of(source, Part::All, Show::Albums(Kind::Person), cx);
    }

    /// Shows the photos of somebody who's on this one.
    fn show_person(&mut self, person: i64, photo: u32, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.close_photo(cx);
        }
        self.browsing.from = Some(Kind::Person);
        self.awaited = Some((photo, Arrival::Selected));
        let source = self.library.shown().0;
        self.show_part_of(source, Part::Album(person), Show::Photos, cx);
    }

    /// Those that are selected on the page of people.
    fn chosen_people(&self) -> Vec<i64> {
        match self.is_people_page() {
            true => self.chosen_albums(),
            false => Vec::new(),
        }
    }

    /// Whether the key for finding others like a photo means people here.
    pub fn is_about_people(&self) -> bool {
        self.is_people_page() || self.person_meant().is_some()
    }

    /// Asks who somebody is: the selected people, the one on screen, or the one in the
    /// open or selected photo. An album gets another name.
    pub fn name_person(&mut self, cx: &mut Context<Self>) {
        if self.rename_album(cx) {
            return;
        }
        if self.is_people_page() {
            return match self.chosen_people() {
                people if people.is_empty() => self.say("Select somebody first", cx),
                people => self.ask_who(Who::People(people), cx),
            };
        }
        if let Some(person) = self.person_meant() {
            return self.ask_who(Who::People(vec![person]), cx);
        }
        if self.status.model(Model::Faces) == Readiness::Missing {
            self.dialog = Some(Dialog::Model(Model::Faces));
            return cx.notify();
        }
        let faces = self.details.as_ref().map(|(_, photo)| &photo.faces);
        let who = faces.map(|faces| match &faces[..] {
            [] => Err("Pica sees nobody's face here"),
            [face] => Ok(whom(face)),
            // One after the other.
            faces => {
                let unknown = faces.iter().find(|face| face.name.is_empty());
                unknown
                    .map(whom)
                    .ok_or("Everybody has a name. Choose a face in the card")
            }
        });
        match who {
            Some(Ok(who)) => self.ask_who(who, cx),
            Some(Err(why)) => {
                if why.contains("card") && !self.has(Setting::Info) {
                    self.toggle_info(cx);
                }
                self.say(why, cx);
            }
            None => self.say("Select one photo first", cx),
        }
    }

    fn ask_who(&mut self, who: Who, cx: &mut Context<Self>) {
        let (ponder, portray) = (self.library.ponderer(), self.library.portrayer());
        let found = cx.background_spawn(async move {
            let puzzle = ponder(who)?;
            let pictures = portray(&puzzle.faces, LARGE as u32 * 2).into_iter();
            anyhow::Ok((puzzle, pictures.map(|one| one.map(image)).collect()))
        });
        self.people.asking = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.people.asking = None;
                match found {
                    Err(error) => this.say(format!("{error:#}"), cx),
                    Ok(_) if this.dialog.is_some() || this.editing.typing.is_some() => {}
                    Ok((puzzle, pictures)) => {
                        let name = puzzle.name.clone();
                        let naming = Naming::new(puzzle, pictures);
                        this.dialog = Some(Dialog::Person(naming));
                        this.start_typing(Field::Person, name, cx);
                    }
                }
            });
        }));
    }

    fn with_naming(&mut self, change: impl FnOnce(&mut Naming, &str)) {
        let words = self.editing.typing.as_ref();
        let words = words.map_or(String::new(), |typing| typing.text.clone());
        if let Some(Dialog::Person(naming)) = &mut self.dialog {
            change(naming, &words);
        }
    }

    pub fn person_typed(&mut self) {
        self.with_naming(Naming::typed);
    }

    pub fn step_guess(&mut self, by: isize) {
        self.with_naming(|naming, words| naming.step(by, words));
    }

    /// Does what the user has said who somebody is.
    pub fn finish_naming(&mut self, naming: Naming, words: &str, cx: &mut Context<Self>) {
        let said = naming.say(words);
        self.leave_naming(&naming, cx);
        let Some((say, words, into)) = said else {
            return;
        };
        // There's nobody left on their page if they are somebody else.
        let gone = match (&naming.puzzle.who, self.person_shown()) {
            (Who::People(people), Some(shown)) => people.contains(&shown),
            _ => false,
        };
        let into = into.filter(|_| gone);
        self.tell(say, words, cx, move |this, cx| {
            if let Some(person) = into {
                this.show_part_of(this.view.source, Part::Album(person), Show::Photos, cx);
            }
        });
    }

    /// Gives back what the pictures in the question took.
    pub fn leave_naming(&mut self, naming: &Naming, cx: &mut Context<Self>) {
        for picture in naming.pictures.iter().flatten() {
            cx.drop_image(picture.clone(), None);
        }
    }

    /// Takes the selected photos away from the person on screen, or stops showing the
    /// selected people. Returns whether it's about people at all.
    pub fn discard_people(&mut self, cx: &mut Context<Self>) -> bool {
        let chosen = self.chosen_people();
        let page = self.person_meant();
        if self.is_people_page() || page.is_some() {
            let mut people: Vec<i64> = chosen.into_iter().chain(page).collect();
            let all = people.len();
            people.retain(|person| self.view.people.contains(person));
            if people.is_empty() {
                self.say(
                    match all {
                        0 => "Select somebody first",
                        _ => "They come from a cloud library, and stay as long as they're there",
                    },
                    cx,
                );
                return true;
            }
            let words = match people.len() {
                1 => "They won't be shown. ⌘Z brings them back".to_owned(),
                _ => format!(
                    "{} won't be shown. ⌘Z brings them back",
                    browse::count(Kind::Person, people.len() as u32)
                ),
            };
            self.tell(Say::Ignore(people, true), words, cx, move |this, cx| {
                if page.is_some() {
                    this.go_out(cx);
                }
            });
            return true;
        }
        let Some(person) = self.person_shown() else {
            return false;
        };
        let photos = self.targets();
        if !photos.is_empty() {
            let who = match self.view.name.as_deref() {
                Some("") | None => "them",
                Some(name) => name,
            };
            let words = match photos.len() {
                1 => format!("That's not {who}"),
                count => format!("That's not {who} in {}", text::photos(count as u32)),
            };
            self.tell(Say::Not(person, photos), words, cx, |_, _| {});
        }
        true
    }

    /// Tells the library something that can be undone.
    fn tell(
        &mut self,
        say: Say,
        words: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        self.hear(
            || say,
            cx,
            move |this, before, cx| {
                let before = Rc::new(RefCell::new(before));
                this.editing.history.push(Step::People(before));
                this.say(words, cx);
                then(this, cx);
            },
        );
    }

    /// Takes back what the user has said about people, or says it again.
    pub fn undo_people(&mut self, before: Rc<RefCell<Before>>, back: bool, cx: &mut Context<Self>) {
        let now = before.clone();
        let say = move || Say::Back(before.borrow().clone());
        self.hear(say, cx, move |this, before, cx| {
            // The way back from there.
            now.replace(before);
            this.say(
                if back {
                    "As it was before"
                } else {
                    "Done again"
                },
                cx,
            );
        });
    }

    /// Everything is heard in the order it was said, and only then does it say what.
    fn hear(
        &mut self,
        say: impl FnOnce() -> Say + 'static,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Before, &mut Context<Self>) + 'static,
    ) {
        let listen = self.library.listener();
        let earlier = self.people.telling.take();
        self.people.untold += 1;
        self.people.telling = Some(cx.spawn(async move |this, cx| {
            if let Some(earlier) = earlier {
                earlier.await;
            }
            let say = say();
            let heard = cx.background_spawn(async move { listen(say) }).await;
            let _ = this.update(cx, |this, cx| {
                this.people.untold -= 1;
                match heard {
                    Ok(before) => then(this, before, cx),
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
                cx.notify();
            });
        }));
    }

    /// Gets pictures of everyone in the photo that the card is about.
    pub fn portray(&mut self, cx: &mut Context<Self>) {
        let details = self.details.as_ref().filter(|_| self.has(Setting::Info));
        let faces = details.map_or(Vec::new(), |(photo, about)| {
            let faces = about.faces.iter();
            faces.map(|face| (*photo, face.place)).collect()
        });
        if faces == self.people.of {
            return;
        }
        self.people.of = faces.clone();
        let old = std::mem::take(&mut self.people.pictures);
        if faces.is_empty() {
            self.people.cutting = None;
            old.into_iter()
                .flatten()
                .for_each(|one| cx.drop_image(one, None));
            return;
        }
        let portray = self.library.portrayer();
        let cut = cx.background_spawn(async move {
            let pictures = portray(&faces, SMALL as u32 * 2).into_iter();
            pictures.map(|one| one.map(image)).collect()
        });
        self.people.cutting = Some(cx.spawn(async move |this, cx| {
            let pictures = cut.await;
            let _ = this.update(cx, |this, cx| {
                this.people.cutting = None;
                this.people.pictures = pictures;
                cx.notify();
            });
        }));
        old.into_iter()
            .flatten()
            .for_each(|one| cx.drop_image(one, None));
    }

    /// Everyone in a photo. A click on a face shows their photos, and one below it asks
    /// who that is.
    pub fn faces(&self, photo: u32, about: &Description, cx: &mut Context<Self>) -> Option<Div> {
        if about.faces.is_empty() {
            return None;
        }
        let there = |face: &Portrait| (photo, face.place);
        let is_same = about
            .faces
            .iter()
            .map(there)
            .eq(self.people.of.iter().copied());
        let faces = about.faces.iter().enumerate().map(|(at, face)| {
            let picture = self.people.pictures.get(at).filter(|_| is_same);
            let (who, person) = (whom(face), face.person);
            let name = match face.name.is_empty() {
                true => "Name…".into(),
                false => SharedString::from(face.name.clone()),
            };
            let id = u64::from(face.face);
            div()
                .w(px(SMALL + 14.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.0))
                .child(
                    portrait(("face", id), picture.cloned().flatten(), SMALL)
                        .when(person.is_some(), |face| {
                            face.hover(|s| s.border_color(rgb(ACCENT)))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(person) = person {
                                this.show_person(person, photo, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id(("who", id))
                        .max_w_full()
                        .truncate()
                        .text_size(px(11.0))
                        .when(face.name.is_empty(), |name| name.text_color(rgb(SECONDARY)))
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .child(name)
                        .on_click(cx.listener(move |this, _, _, cx| this.ask_who(who.clone(), cx))),
                )
        });
        Some(div().flex().flex_wrap().gap(px(8.0)).children(faces))
    }

    /// The question who somebody is.
    pub fn naming(&self, naming: &Naming, cx: &mut Context<Self>) -> Div {
        let typing = self.editing.typing.as_ref();
        let words = typing.map_or("", |typing| &typing.text);
        let rows = naming.rows(words);
        let first = naming.at.unwrap_or(0).saturating_sub(GUESSES - 1);
        let shown = rows.iter().enumerate().skip(first).take(GUESSES);
        let shown = shown.map(|(at, row)| {
            let chosen = Some(at) == naming.at;
            let (name, count): (SharedString, _) = match row {
                Row::Known(guess) => (guess.name.clone().into(), Some(guess.photos)),
                Row::New(name) => (format!("New: “{name}”").into(), None),
            };
            div()
                .id(("guess", at))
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
                    this.with_naming(|naming, _| naming.at = Some(at));
                    this.accept(cx);
                }))
        });
        let more = rows.len().saturating_sub(first + GUESSES);
        let more = (more > 0).then(|| format!("{} more", text::thousands(more as u32)));
        let pictures = naming.pictures.iter().enumerate();
        let pictures =
            pictures.map(|(at, picture)| portrait(("asked", at as u64), picture.clone(), LARGE));
        // One that was given to the wrong person can also be nobody's.
        let wrong = naming.puzzle.now.as_ref().map(|now| {
            let (person, photo) = (now.id, naming.puzzle.faces.first().map(|face| face.0));
            let words = format!("That's not {}", now.name);
            button("wrong", format!("Not {}", now.name)).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.back(window, cx);
                    let say = Say::Not(person, photo.into_iter().collect());
                    this.tell(say, words.clone(), cx, |_, _| {});
                },
            ))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex().gap(px(8.0)).children(pictures))
            .child(typed(typing))
            .child(div().flex().flex_col().children(shown))
            .children(more.map(|more| div().text_color(rgb(SECONDARY)).child(more)))
            .children(wrong.map(|wrong| div().flex().child(wrong)))
    }

    /// What can be done with the selected people.
    pub fn people_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let count = self.stage.borrow().grid.selection.count();
        if !self.is_people_page() || count == 0 || self.status.error.is_some() {
            return None;
        }
        let words = format!("{} selected", browse::count(Kind::Person, count));
        let name = if count > 1 {
            "The Same Person…"
        } else {
            "Name…"
        };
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
                .child(
                    button("name", name)
                        .on_click(cx.listener(|this, _, _, cx| this.name_person(cx))),
                )
                .child(
                    button("ignore", "Don't Show").on_click(cx.listener(|this, _, _, cx| {
                        this.discard_people(cx);
                    })),
                ),
        )
    }

    /// The button that gives the person on screen a name, or another one.
    pub fn name_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        self.person_shown()?;
        let is_known = self.view.name.as_ref().is_some_and(|name| !name.is_empty());
        let button = button("name", if is_known { "Rename…" } else { "Name…" });
        let person = self.person_shown()?;
        Some(
            button
                .when(!is_known, |button| {
                    button.bg(rgb(ACCENT)).hover(|s| s.bg(rgb(0x3399ff)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ask_who(Who::People(vec![person]), cx);
                })),
        )
    }

    /// What the button is called that takes the selected photos away from the person on
    /// screen.
    pub fn not_them(&self) -> Option<String> {
        self.person_shown()?;
        Some(match self.view.name.as_deref() {
            Some("") | None => "Not Them".into(),
            Some(name) => format!("Not {name}"),
        })
    }

    /// What the question is called.
    pub fn naming_title(naming: &Naming) -> String {
        naming.title().into()
    }
}

/// Whom the user means with a face: everyone who looks the same, or only this one if
/// they have a name already, because then it's a mistake.
fn whom(face: &Portrait) -> Who {
    match face.person {
        Some(person) if face.name.is_empty() => Who::People(vec![person]),
        _ => Who::Face(face.face),
    }
}

/// A round picture of a face.
fn portrait(
    id: impl Into<gpui::ElementId>,
    picture: Option<Arc<RenderImage>>,
    size: f32,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(size))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(BORDER))
        .border_2()
        .border_color(rgb(BORDER))
        .children(picture.map(|picture| {
            img(picture)
                .size_full()
                .rounded_full()
                .object_fit(ObjectFit::Cover)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guess(person: Option<i64>, name: &str, is_likely: bool) -> Guess {
        Guess {
            person,
            name: name.into(),
            photos: 3,
            is_likely,
        }
    }

    fn naming(name: &str, guesses: Vec<Guess>) -> Naming {
        let puzzle = Puzzle {
            who: Who::People(vec![9]),
            name: name.into(),
            now: None,
            faces: Vec::new(),
            guesses,
        };
        Naming::new(puzzle, Vec::new())
    }

    fn says(naming: &Naming, words: &str) -> Option<Say> {
        naming.say(words).map(|said| said.0)
    }

    #[test]
    fn whoever_fits_what_is_typed_can_be_chosen() {
        let who = || Who::People(vec![9]);
        let guesses = vec![
            guess(None, "Ada Lovelace", true),
            guess(Some(4), "Bob", false),
            guess(Some(5), "Lola", false),
        ];
        let mut asked = naming("", guesses.clone());
        // They look like somebody, so that's what Enter says.
        let ada = Say::Name(who(), "Ada Lovelace".into());
        assert_eq!(says(&asked, ""), Some(ada.clone()));
        asked.step(1, "");
        assert_eq!(says(&asked, ""), Some(Say::Same(who(), 4)));
        asked.step(9, "");
        assert_eq!(says(&asked, ""), Some(Say::Same(who(), 5)));

        asked.typed("lo");
        assert_eq!(asked.rows("lo").len(), 3);
        assert_eq!(says(&asked, "lo"), Some(ada));
        asked.step(2, "lo");
        assert_eq!(says(&asked, "lo"), Some(Say::Name(who(), "lo".into())));
        asked.typed("bob ");
        assert_eq!(asked.rows("bob ").len(), 1);
        assert_eq!(says(&asked, "bob "), Some(Say::Same(who(), 4)));
        asked.typed(" Eve ");
        assert_eq!(says(&asked, " Eve "), Some(Say::Name(who(), "Eve".into())));

        // Nobody is suggested who doesn't look like it.
        let asked = naming("", guesses[1..].to_vec());
        assert_eq!((asked.rows("").len(), says(&asked, "")), (2, None));
        assert_eq!(says(&naming("", Vec::new()), ""), None);
        // Whoever has a name can keep it.
        let asked = naming("Eve", guesses);
        assert_eq!(says(&asked, "Eve"), Some(Say::Name(who(), "Eve".into())));
    }

    #[test]
    fn a_wrong_name_is_about_one_face() {
        let face = |person, name: &str| Portrait {
            face: 7,
            place: Place::default(),
            person,
            name: name.into(),
        };
        assert_eq!(whom(&face(None, "")), Who::Face(7));
        assert_eq!(whom(&face(Some(3), "")), Who::People(vec![3]));
        assert_eq!(whom(&face(Some(3), "Ada")), Who::Face(7));
    }
}
