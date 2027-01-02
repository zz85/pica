//! Pages with suggestions: what could go, and what could be an album. Also keeps up
//! with what Pica would pick or reject of any photos, which is in [`crate::advice`].
//!
//! The first time, Pica has to look at all photos, which takes a while. So what's
//! on a page changes until that's done, but never under the user's hands. What to
//! do with photos that could go is in [`crate::clean`].

use crate::{
    advice::Left,
    dialog::{Dialog, chip},
    editing::Step,
    text,
    window::{Pica, SECONDARY, button, overlay},
};
use gpui::{
    AppContext as _, Context, Div, IntoElement, SharedString, Stateful, Task, div, prelude::*, px,
};
use pica_library::{
    Advice, Auto, Fault, Filter, Idea, Ideas, Kind, Part, Readiness, Review, Scope, Search, Share,
    Show, dates,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Previews of no more photos than this are fetched without asking. If no more than
/// this were never looked at, that also doesn't need a question.
pub const FEW: usize = 500;
/// What a preview is, on average.
const PREVIEW: u64 = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    CleanUp,
    /// All ideas for albums.
    Albums,
    /// One of them.
    Idea,
}

/// What the user wants to see that only comes from looking at photos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    CleanUp,
    Albums,
    Auto(Auto),
}

/// What's suggested, and for which photos.
#[derive(Default)]
pub struct Suggesting {
    pub scope: Scope,
    /// What the user calls these photos.
    pub about: SharedString,
    pub review: Option<Review>,
    /// The user has asked to go through everything, and not only through what was
    /// taken at the same time.
    pub is_thorough: bool,
    /// What the user wants to see of that. The first there is, if it's none.
    pub fault: Option<Fault>,
    /// How many of each fault the user hasn't said anything about, and how many
    /// bytes they are.
    pub open: [(u32, u64); 5],
    /// How many are rejected already.
    pub rejected: u32,
    pub ideas: Option<Ideas>,
    /// What the latest advice was about, and how far Pica went for it.
    advised: Option<(Scope, Search)>,
    /// Whether there will be a better one.
    is_advising: bool,
    /// How many photos there were then, without what Pica thinks of them.
    of: Option<u32>,
    /// The question that's being answered comes from something the user has decided.
    was_decided: bool,
    pub left: Left,
    pub asking: Option<Task<()>>,
    /// There'll be an answer in a moment.
    is_answering: bool,
    /// Something has changed since the last answer.
    pub is_stale: bool,
    /// The user has decided something since the last question.
    pub is_outdated: bool,
    was_looking: bool,
    has_fetched: bool,
}

enum Found {
    Review(Review),
    Ideas(Ideas),
    Idea(Idea),
    Advice(Advice),
}

/// The part of the library that a page shows.
pub fn page_of(part: &Part) -> Option<Page> {
    match part {
        Part::Faulty(_) => Some(Page::CleanUp),
        Part::Ideas(_) => Some(Page::Albums),
        Part::Idea(..) => Some(Page::Idea),
        _ => None,
    }
}

/// Whether two parts are the same page, although there may be more on it now.
pub fn is_same_page(one: &Part, other: &Part) -> bool {
    match (one, other) {
        (Part::Faulty(one), Part::Faulty(other)) => one.fault == other.fault,
        (Part::Ideas(_), Part::Ideas(_)) | (Part::Tray(_), Part::Tray(_)) => true,
        (Part::Idea(one, _), Part::Idea(other, _)) => one.span == other.span,
        (Part::Found(one), Part::Found(other)) => one.is_same_search(other),
        _ => one == other,
    }
}

/// What to call an idea: its name, or else its days.
pub fn title(idea: &Idea) -> String {
    match idea.name.is_empty() {
        true => text::days((dates::day(idea.span.0), dates::day(idea.span.1))),
        false => idea.name.clone(),
    }
}

impl Pica {
    /// The page that's on screen, or will be in a moment.
    pub fn page(&self) -> Option<Page> {
        page_of(&self.library.shown().1)
    }

    /// Whether nobody can say what photos are worth, because that takes a model that isn't
    /// there. Asks for it then.
    pub fn lacks_judge(&mut self, wish: Wish, cx: &mut Context<Self>) -> bool {
        let lacks = self.status.judge() == Readiness::Missing;
        if lacks {
            self.dialog = Some(Dialog::Judge(wish));
            cx.notify();
        }
        lacks
    }

    /// The model is on its way.
    pub fn grant(&mut self, wish: Wish, cx: &mut Context<Self>) {
        // The window only hears of that in a moment.
        self.status.models = self.library.status().models;
        match wish {
            Wish::CleanUp => self.clean_up(cx),
            Wish::Albums => self.suggest_albums(cx),
            Wish::Auto(auto) => self.follow_auto(auto, cx),
        }
    }

    pub fn suggest_albums(&mut self, cx: &mut Context<Self>) {
        if self.lacks_judge(Wish::Albums, cx) {
            return;
        }
        if self.page() != Some(Page::Albums) {
            self.show_page(Part::Ideas([].into()), Show::Albums(Kind::Album), cx);
        }
    }

    /// Shows a page about the photos on screen.
    pub fn show_page(&mut self, part: Part, show: Show, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.close_photo(cx);
        }
        let (source, shown, how) = self.library.shown();
        let mut next = match page_of(&shown) {
            // From one page to another. What was left out here isn't there either.
            Some(Page::CleanUp | Page::Albums) => Suggesting {
                scope: self.suggesting.scope.clone(),
                about: self.suggesting.about.clone(),
                ..Suggesting::default()
            },
            _ => Suggesting {
                scope: Scope {
                    source,
                    part: shown,
                    show: match how {
                        Show::Event(_) => how,
                        _ => Show::Photos,
                    },
                    filter: Filter::default(),
                },
                about: self.heading().0,
                ..Suggesting::default()
            },
        };
        next.was_looking = self.status.look.is_some();
        let source = next.scope.source;
        self.suggesting = next;
        self.change_filter(cx, |filter| *filter = Filter::default());
        self.library.show_only(source, part, show);
        self.follow_suggestions(cx);
    }

    /// The user thinks differently about some photos now.
    pub fn weigh_again(&mut self, cx: &mut Context<Self>) {
        self.prompting.is_stale = true;
        if self.auto().is_some() {
            (self.suggesting.is_stale, self.suggesting.is_outdated) = (true, true);
            self.follow_soon(cx);
        }
    }

    /// Asks again in a moment, and not only when it's time for that. Somebody who
    /// decides one photo after another gets one answer for all of them.
    pub fn follow_soon(&mut self, cx: &mut Context<Self>) {
        if !self.suggesting.is_answering {
            self.suggesting.asking = None;
            self.follow_after(SOON, cx);
        }
    }

    /// Asks what to suggest, again and again as long as there's more to find.
    pub fn follow_suggestions(&mut self, cx: &mut Context<Self>) {
        let looking = self.status.look.is_some();
        let was_looking = std::mem::replace(&mut self.suggesting.was_looking, looking);
        let is_over = was_looking && !looking;
        self.suggesting.is_stale |= is_over;
        if self.page().is_none() && self.auto().is_none() {
            (self.suggesting.asking, self.suggesting.is_answering) = (None, false);
            return;
        }
        // The same about other photos can't wait until it's time for that.
        let is_new = !self.suggesting.is_answering && self.is_unadvised();
        if self.suggesting.asking.is_some() && !is_over && !is_new {
            return;
        }
        self.follow_after(Duration::ZERO, cx);
    }

    fn follow_after(&mut self, rest: Duration, cx: &mut Context<Self>) {
        self.suggesting.is_answering = false;
        self.suggesting.asking = Some(cx.spawn(async move |this, cx| {
            let mut rest = rest;
            loop {
                if !rest.is_zero() {
                    cx.background_executor().timer(rest).await;
                }
                let started = Instant::now();
                match this.update(cx, Self::ask) {
                    Ok(Some(asked)) => {
                        let _ = this.update(cx, |this, _| this.suggesting.is_answering = true);
                        let found = asked.await;
                        if this.update(cx, |this, cx| this.found(found, cx)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
                // A large library takes longer, and shouldn't keep a Mac busy. But the
                // user can see what has changed if it was their doing.
                let took = started.elapsed();
                let is_outdated = this.read_with(cx, |this, _| this.suggesting.is_outdated);
                rest = match is_outdated {
                    Ok(true) => (took * 3).clamp(SOON, FEWEST_REST * 3),
                    _ => (took * 20).clamp(FEWEST_REST, LONGEST_REST),
                };
            }
        }));
    }

    /// Whether the user is busy with some of what's on the page.
    fn is_page_in_use(&self) -> bool {
        let stage = self.stage.borrow();
        stage.grid.selection.count() > 0 || stage.viewer.is_some() || self.dialog.is_some()
    }

    /// Whether there's more to come on the page.
    #[cfg(feature = "shot")]
    pub fn is_suggesting(&self) -> bool {
        let suggesting = &self.suggesting;
        let is_busy = match self.page() {
            Some(Page::CleanUp) => suggesting.review.as_ref().is_none_or(|r| r.is_busy),
            Some(Page::Albums) => suggesting.ideas.as_ref().is_none_or(|i| i.is_busy),
            Some(Page::Idea) => return false,
            None if self.auto().is_none() => return false,
            None => self.is_unadvised() || suggesting.is_advising && !self.is_page_in_use(),
        };
        is_busy || suggesting.is_answering || suggesting.is_stale && !self.is_page_in_use()
    }

    /// Finds out more about what's on the page, if there is more.
    fn ask(&mut self, cx: &mut Context<Self>) -> Option<Task<anyhow::Result<Found>>> {
        let part = self.library.shown().1;
        let Some(page) = page_of(&part) else {
            return self.ask_advice(cx);
        };
        let in_use = self.is_page_in_use();
        let suggesting = &mut self.suggesting;
        let (is_new, is_busy) = match page {
            Page::CleanUp => {
                let review = suggesting.review.as_ref();
                (review.is_none(), review.is_some_and(|r| r.is_busy))
            }
            Page::Albums => {
                let ideas = suggesting.ideas.as_ref();
                (ideas.is_none(), ideas.is_some_and(|i| i.is_busy))
            }
            Page::Idea => (false, false),
        };
        if !is_new && (in_use || !is_busy && !suggesting.is_stale) {
            return None;
        }
        (suggesting.is_stale, suggesting.is_outdated) = (false, false);
        if let Part::Idea(idea, _) = part {
            let choose = self.library.chooser();
            return Some(cx.background_spawn(async move { choose(&idea).map(Found::Idea) }));
        }
        if let (Part::Ideas(_), Part::Idea(..)) = (&part, &suggesting.scope.part) {
            // One idea has no others in it.
            suggesting.scope = Scope {
                source: suggesting.scope.source,
                ..Scope::default()
            };
        }
        let scope = suggesting.scope.clone();
        Some(match part {
            Part::Ideas(_) => {
                let find = self.library.idea_finder();
                cx.background_spawn(async move { find(&scope).map(Found::Ideas) })
            }
            _ => {
                let find = self.library.reviewer();
                let search = match suggesting.is_thorough {
                    true => Search::Everything,
                    false => Search::SameTime(FEW as u32),
                };
                cx.background_spawn(async move { find(&scope, search).map(Found::Review) })
            }
        })
    }

    /// What the next advice has to be about, and how far to go for it.
    fn wanted(&self) -> Option<(Scope, Search)> {
        let search = match self.auto()? {
            Auto::Rejects if !self.suggesting.is_thorough => Search::SameTime(FEW as u32),
            // Without having looked at all of them, there's no telling which are best.
            _ => Search::Everything,
        };
        Some((self.library.scope(), search))
    }

    /// Whether the photos on screen were only chosen by what was known by chance.
    fn is_unadvised(&self) -> bool {
        let wanted = self.wanted();
        wanted.is_some() && wanted != self.suggesting.advised
    }

    /// Finds out more about what Pica would pick or reject, if there is more.
    fn ask_advice(&mut self, cx: &mut Context<Self>) -> Option<Task<anyhow::Result<Found>>> {
        let (scope, search) = self.wanted()?;
        let in_use = self.is_page_in_use();
        let advice = self.view.advice.as_ref();
        let of = advice.filter(|advice| advice.scope == scope);
        let of = of.map(|_| self.view.all);
        let suggesting = &mut self.suggesting;
        let advised = suggesting.advised.as_ref();
        if advised.is_none_or(|advised| advised.0 != scope) {
            (suggesting.has_fetched, suggesting.of) = (false, None);
        }
        // Some may have come or gone.
        suggesting.is_stale |= suggesting.of.is_some() && of.is_some() && suggesting.of != of;
        let is_new = advised.is_none_or(|advised| (&advised.0, advised.1) != (&scope, search));
        let waits = in_use && !suggesting.is_outdated;
        if !is_new && (waits || !suggesting.is_advising && !suggesting.is_stale) {
            return None;
        }
        suggesting.was_decided = std::mem::take(&mut suggesting.is_outdated);
        (suggesting.is_stale, suggesting.of) = (false, of.or(suggesting.of));
        let advise = self.library.adviser();
        Some(cx.background_spawn(async move { advise(&scope, search).map(Found::Advice) }))
    }

    /// Goes by new advice, unless the user has moved on or is in the middle of
    /// something.
    fn follow_advice(&mut self, advice: anyhow::Result<Advice>, cx: &mut Context<Self>) {
        let Some((scope, search)) = self.wanted() else {
            return;
        };
        let in_use = self.is_page_in_use();
        let suggesting = &mut self.suggesting;
        let is_first = suggesting.advised.as_ref() != Some(&(scope.clone(), search));
        let is_late = suggesting.is_outdated || in_use && !suggesting.was_decided;
        match advice {
            // It's about what was there before.
            Ok(advice) if advice.scope != scope => {}
            Ok(_) if is_late && !is_first => suggesting.is_stale = true,
            Ok(advice) => {
                let review = &advice.review;
                let few = [&review.unseen, &review.likely];
                let few = few.into_iter().find(|photos| photos.len() <= FEW);
                if let Some(few) = few.filter(|few| !few.is_empty())
                    && !suggesting.has_fetched
                {
                    self.library.fetch(few);
                }
                suggesting.has_fetched = true;
                suggesting.is_advising = review.is_busy;
                suggesting.advised = Some((scope, search));
                self.library.follow_advice(Arc::new(advice));
            }
            Err(error) => {
                // Asking the same again wouldn't help.
                suggesting.is_advising = false;
                suggesting.advised = Some((scope, search));
                self.say(format!("{error:#}"), cx);
            }
        }
        cx.notify();
    }

    /// Whether there's better advice to come.
    pub fn is_still_looking(&self) -> bool {
        self.suggesting.is_advising || self.is_unadvised()
    }

    /// Shows what was found, unless the user has moved on.
    fn found(&mut self, found: anyhow::Result<Found>, cx: &mut Context<Self>) {
        self.suggesting.is_answering = false;
        let (_, part, _) = self.library.shown();
        let found = match found {
            Ok(Found::Advice(advice)) => return self.follow_advice(Ok(advice), cx),
            Err(error) if page_of(&part).is_none() => return self.follow_advice(Err(error), cx),
            found => found,
        };
        let is_first = match page_of(&part) {
            Some(Page::CleanUp) => self.suggesting.review.is_none(),
            _ => self.suggesting.ideas.is_none(),
        };
        if !is_first && (self.suggesting.is_outdated || self.is_page_in_use()) {
            // It could bring back what the user has just said no to, or change what
            // is being decided.
            self.suggesting.is_stale = true;
            return;
        }
        match (found, part) {
            (Ok(Found::Review(review)), Part::Faulty(_)) => {
                let few = [&review.unseen, &review.likely];
                let few = few.into_iter().find(|photos| photos.len() <= FEW);
                if let Some(few) = few.filter(|few| !few.is_empty())
                    && !self.suggesting.has_fetched
                {
                    self.library.fetch(few);
                }
                self.suggesting.has_fetched = true;
                self.suggesting.review = Some(review);
                self.count_suggestions();
                self.show_fault(cx);
            }
            (Ok(Found::Ideas(ideas)), Part::Ideas(_)) => {
                self.turn_to(Part::Ideas(ideas.ideas.clone().into()));
                self.suggesting.ideas = Some(ideas);
            }
            // For when the user comes back from the one that's open now.
            (Ok(Found::Ideas(ideas)), Part::Idea(..)) => self.suggesting.ideas = Some(ideas),
            (Ok(Found::Idea(idea)), Part::Idea(old, share)) if old.span == idea.span => {
                self.turn_to(Part::Idea(Arc::new(idea), share));
            }
            (Err(error), _) => {
                // Asking the same again wouldn't help.
                self.suggesting.review.get_or_insert_default().is_busy = false;
                self.suggesting.ideas.get_or_insert_default().is_busy = false;
                self.say(format!("{error:#}"), cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Shows something else on the same page.
    pub fn turn_to(&mut self, part: Part) {
        let shown = self.library.shown();
        if part != shown.1 {
            let to = (shown.0, part, shown.2);
            // The way back from there is still the same.
            if let Some(hop) = self.browsing.trail.last_mut()
                && hop.to == shown
            {
                hop.to = to.clone();
            }
            self.library.show_only(to.0, to.1, to.2);
        }
    }

    /// Opens one of the ideas on screen.
    pub fn open_idea(&mut self, number: usize, cx: &mut Context<Self>) {
        let Part::Ideas(ideas) = &self.view.part else {
            return;
        };
        if let Some(idea) = ideas.get(number).cloned() {
            if (1..=FEW).contains(&(idea.unseen as usize)) {
                self.library.fetch(&idea.all);
            }
            let part = Part::Idea(idea, Share::Best);
            self.library.show_only(self.view.source, part, Show::Photos);
            cx.notify();
        }
    }

    /// The idea that's open, and how many of its photos are shown.
    fn idea(&self) -> Option<(Arc<Idea>, Share)> {
        match self.library.shown().1 {
            Part::Idea(idea, share) => Some((idea, share)),
            _ => None,
        }
    }

    fn show_share(&mut self, share: Share, cx: &mut Context<Self>) {
        if let Some((idea, _)) = self.idea() {
            self.turn_to(Part::Idea(idea, share));
            cx.notify();
        }
    }

    /// Goes to the other suggestions on this page: the next kind of photos that
    /// could go, more photos of an idea than the best ones, or another day. Or the
    /// other way round.
    pub fn next_suggestions(&mut self, by: isize, cx: &mut Context<Self>) {
        match self.idea() {
            _ if self.day_shown().is_some() => self.next_day(by, cx),
            _ if self.auto().is_some() => self.other_share(cx),
            Some((idea, share)) => {
                let shares = idea.shares();
                let now = shares.iter().position(|own| *own == share).unwrap_or(0);
                let next = (now as isize + by).rem_euclid(shares.len() as isize);
                self.show_share(shares[next as usize], cx);
            }
            None => self.next_fault(by, cx),
        }
    }

    /// Asks what to call the album that an idea becomes, and where to put it.
    pub fn save_idea(&mut self, cx: &mut Context<Self>) {
        if let Some((idea, share)) = self.idea() {
            self.choose_album(idea.photos(share).clone(), Some(title(&idea)), cx);
        }
    }

    /// Never suggests some albums again: those that are selected, or the open one.
    pub fn decline_ideas(&mut self, cx: &mut Context<Self>) {
        let open = self.idea();
        let ideas: Vec<Arc<Idea>> = match (&open, &self.view.part) {
            (Some((idea, _)), _) => vec![idea.clone()],
            (None, Part::Ideas(ideas)) => {
                let grid = &self.stage.borrow().grid;
                let is_selected = |at: usize| {
                    let card = self.view.photos.get(at);
                    card.is_some_and(|photo| grid.selection.contains(*photo))
                };
                let cards = self.view.albums.iter().enumerate();
                let cards = cards.filter(|(at, _)| is_selected(*at));
                cards
                    .filter_map(|(_, number)| ideas.get(*number as usize).cloned())
                    .collect()
            }
            _ => return,
        };
        if ideas.is_empty() {
            return;
        }
        self.set_declined(&ideas, true);
        if open.is_some() {
            self.go_out(cx);
        }
        let words = match &ideas[..] {
            [idea] => format!("“{}” won't be suggested again", title(idea)),
            ideas => format!("These {} won't be suggested again", ideas.len()),
        };
        self.say(format!("{words}. ⌘Z undoes that"), cx);
        self.editing.history.push(Step::Decline(ideas));
    }

    /// Leaves ideas out, or puts them back in their place.
    pub fn set_declined(&mut self, ideas: &[Arc<Idea>], decline: bool) {
        for idea in ideas {
            self.library.decline(idea, decline);
        }
        self.suggesting.is_outdated = true;
        let Some(known) = &mut self.suggesting.ideas else {
            return;
        };
        let is_one = |idea: &Arc<Idea>| ideas.iter().any(|own| own.span == idea.span);
        known.ideas.retain(|idea| !is_one(idea));
        if !decline {
            known.ideas.extend(ideas.iter().cloned());
            known
                .ideas
                .sort_by_key(|idea| std::cmp::Reverse(idea.span.1));
        }
        let list = known.ideas.clone();
        if self.page() == Some(Page::Albums) {
            self.turn_to(Part::Ideas(list.into()));
        }
    }

    /// The ideas as they were when one of them was opened.
    pub fn known_ideas(&self) -> Part {
        let known = self.suggesting.ideas.as_ref();
        let ideas = known.map_or(Vec::new(), |known| known.ideas.clone());
        Part::Ideas(ideas.into())
    }

    /// Why a page is empty.
    pub fn nothing_suggested(&self) -> Option<&'static str> {
        let suggesting = &self.suggesting;
        let (review, ideas) = (suggesting.review.as_ref(), suggesting.ideas.as_ref());
        let (is_busy, nothing) = match self.page()? {
            Page::CleanUp => {
                let all = suggesting.open.iter().any(|open| open.0 > 0);
                let some = review.is_some_and(|review| !review.is_thorough);
                let nothing = match (all, some) {
                    (true, _) => "Nothing like that here",
                    (false, true) => "Nothing was taken twice at the same time",
                    (false, false) => "There's nothing to clean up here",
                };
                (review.is_none_or(|review| review.is_busy), nothing)
            }
            Page::Albums => (
                ideas.is_none_or(|ideas| ideas.is_busy),
                "There's no idea for an album here",
            ),
            Page::Idea => (false, "No photos here"),
        };
        Some(if is_busy {
            self.still_looking()
        } else {
            nothing
        })
    }

    /// Why there's nothing yet.
    pub fn still_looking(&self) -> &'static str {
        match self.status.judge() {
            Readiness::Coming(_) => "Getting the model that looks at your photos…",
            _ => "Looking at your photos…",
        }
    }

    /// What's suggested, and what to do with that. It's there while nothing is
    /// selected.
    pub fn suggestion_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let page = page_of(&self.view.part)?;
        let unused = self.stage.borrow().grid.selection.count() == 0;
        if self.status.error.is_some() || !unused {
            return None;
        }
        let (words, buttons) = match page {
            Page::CleanUp => self.clean_bar(cx),
            Page::Albums => self.ideas_bar(),
            Page::Idea => self.idea_bar(cx),
        };
        bar_of(words, buttons)
    }

    fn ideas_bar(&self) -> (Vec<String>, Vec<Stateful<Div>>) {
        let ideas = self.suggesting.ideas.as_ref();
        let more = ideas.is_some_and(|ideas| ideas.is_busy && !ideas.ideas.is_empty());
        let words = "Pica is still looking at your photos, so there may be more";
        (more.then(|| words.into()).into_iter().collect(), Vec::new())
    }

    fn idea_bar(&self, cx: &mut Context<Self>) -> (Vec<String>, Vec<Stateful<Div>>) {
        let Part::Idea(idea, now) = &self.view.part else {
            return Default::default();
        };
        let choices = idea.shares().into_iter().map(|share| {
            let count = text::thousands(idea.photos(share).len() as u32);
            let (id, label) = match share {
                Share::Best => ("best", format!("The Best {count}")),
                Share::Each => ("each", format!("One of Each {count}")),
                Share::All => ("all of it", format!("All {count}")),
            };
            chip(id, label, share == *now)
                .on_click(cx.listener(move |this, _, _, cx| this.show_share(share, cx)))
        });
        let mut buttons: Vec<_> = choices.collect();
        let mut words = Vec::new();
        if self.status.fetch.is_some() {
            buttons.push(self.stop_fetching(cx));
        } else if idea.unseen as usize > FEW {
            words.push(format!(
                "Pica knows {} only by their dates",
                text::photos(idea.unseen)
            ));
            buttons.push(self.fetch_button("Look at Them", idea.unseen, cx, |this| {
                let idea = this.idea();
                idea.map_or(Vec::new(), |(idea, _)| idea.all.clone())
            }));
        }
        buttons.push(
            button("decline", "Not Interested")
                .on_click(cx.listener(|this, _, _, cx| this.decline_ideas(cx))),
        );
        buttons.push(
            chip("save idea", "Save as Album…", true)
                .on_click(cx.listener(|this, _, _, cx| this.save_idea(cx))),
        );
        (words, buttons)
    }

    /// Gets previews of photos, so that Pica can look at them. `count` is how many
    /// of them have none.
    pub fn fetch_button(
        &self,
        what: &'static str,
        count: u32,
        cx: &mut Context<Self>,
        photos: fn(&Self) -> Vec<u32>,
    ) -> Stateful<Div> {
        let size = text::bytes(u64::from(count) * PREVIEW);
        button(what, format!("{what}, about {size}")).on_click(cx.listener(
            move |this, _, _, cx| {
                this.library.fetch(&photos(this));
                cx.notify();
            },
        ))
    }

    pub fn stop_fetching(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        button("stop", "Stop Fetching Previews").on_click(cx.listener(|this, _, _, cx| {
            this.library.fetch(&[]);
            this.status.fetch = None;
            cx.notify();
        }))
    }
}

/// A bar across the bottom of the photos: what there is to say, and to do.
pub fn bar_of(words: Vec<String>, buttons: Vec<Stateful<Div>>) -> Option<Div> {
    if words.is_empty() && buttons.is_empty() {
        return None;
    }
    let words = words.into_iter().enumerate().map(|(at, words)| {
        div()
            .whitespace_nowrap()
            .when(at > 0, |s| s.text_color(gpui::rgb(SECONDARY)))
            .child(words)
    });
    Some(
        overlay()
            .bottom(px(10.0))
            .left(px(10.0))
            .right(px(10.0))
            .flex()
            .items_center()
            .gap_3()
            .occlude()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .gap_4()
                    .children(words),
            )
            .children(buttons),
    )
}

/// Between two questions.
const FEWEST_REST: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(10);
/// After the user has decided something.
const SOON: Duration = Duration::from_millis(300);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idea_without_a_name_goes_by_its_days() {
        let day = 86_400_000;
        let mut idea = Idea {
            span: (0, 3 * day),
            ..Idea::default()
        };
        assert_eq!(title(&idea), "1–4 January 1970");
        idea.name = "Lisbon".into();
        assert_eq!(title(&idea), "Lisbon");
    }
}
