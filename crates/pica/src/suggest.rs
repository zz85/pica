//! Pages with suggestions: what could go, what to pick, and what could be an album.
//!
//! The first time, Pica has to look at all photos, which takes a while. So what's
//! on a page changes until that's done, but never under the user's hands. What to
//! do with photos that could go is in [`crate::clean`].

use crate::{
    dialog::chip,
    editing::Step,
    text,
    window::{Pica, SECONDARY, button, overlay},
};
use gpui::{
    AppContext as _, Context, Div, IntoElement, SharedString, Stateful, Task, div, prelude::*, px,
};
use pica_library::{
    Fault, Filter, Flag, Given, Idea, Ideas, Kind, Part, Review, Scope, Search, Share, Show, Stack,
    dates,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Previews of no more photos than this are fetched without asking. If no more than
/// this were never looked at, that also doesn't need a question.
const FEW: usize = 500;
/// What a preview is, on average.
const PREVIEW: u64 = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    CleanUp,
    /// All ideas for albums.
    Albums,
    /// One of them.
    Idea,
    /// The best of some photos, to be picked.
    Picks,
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
    given: Given,
    /// Whether there will be a better answer to what to pick. None if there's no
    /// answer yet.
    is_choosing: Option<bool>,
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
    Picks(Idea, bool),
}

/// The part of the library that a page shows.
pub fn page_of(part: &Part) -> Option<Page> {
    match part {
        Part::Faulty(_) => Some(Page::CleanUp),
        Part::Ideas(_) => Some(Page::Albums),
        Part::Idea(idea, _) if idea.is_picks => Some(Page::Picks),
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
        _ if idea.is_picks => format!("Best of {}", idea.name),
        true => text::days((dates::day(idea.span.0), dates::day(idea.span.1))),
        false => idea.name.clone(),
    }
}

impl Pica {
    /// The page that's on screen, or will be in a moment.
    pub fn page(&self) -> Option<Page> {
        page_of(&self.library.shown().1)
    }

    pub fn suggest_albums(&mut self, cx: &mut Context<Self>) {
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
            Some(Page::CleanUp | Page::Albums | Page::Picks) => Suggesting {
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

    /// Suggests which photos to pick: of those that are selected, or of all on screen.
    /// On that page, picks them.
    pub fn auto_pick(&mut self, cx: &mut Context<Self>) {
        if self.page() == Some(Page::Picks) {
            return self.pick_suggested(cx);
        }
        let chosen = self.is_choice() && !self.is_overview();
        // A page has its own reasons for what's on it, and cards stand for others.
        let all = self.page().is_some() || self.is_overview() || self.library.filter().is_off();
        let given = match chosen || !all {
            true => {
                let grid = &self.stage.borrow().grid;
                let photos = match chosen {
                    true => grid.selection.among(grid.photos()),
                    false => grid.photos().to_vec(),
                };
                let is_folded = |photo: &u32| matches!(self.stack_at(*photo), Stack::Folded(_));
                let folded = photos.iter().copied().filter(is_folded).collect();
                Given { photos, folded }
            }
            false => Given::default(),
        };
        let nothing = Idea {
            is_picks: true,
            ..Idea::default()
        };
        let page = |idea: &Idea| Part::Idea(Arc::new(idea.clone()), Share::Best);
        self.show_page(page(&nothing), Show::Photos, cx);
        if chosen {
            self.suggesting.about = text::photos(given.photos.len() as u32).into();
        }
        self.suggesting.given = given;
        self.turn_to(page(&Idea {
            name: self.suggesting.about.to_string(),
            ..nothing
        }));
    }

    /// Those of the best that the user hasn't said anything about.
    fn open_picks(&self, idea: &Idea, share: Share) -> impl Iterator<Item = u32> {
        let marks = self.library.marks();
        let photos = idea.photos(share).iter().copied();
        photos.filter(|photo| marks.get(*photo).flag() == Flag::Undecided)
    }

    fn pick_suggested(&mut self, cx: &mut Context<Self>) {
        let Some((idea, share)) = self.idea().filter(|(_, share)| *share != Share::All) else {
            return;
        };
        let photos: Vec<u32> = self.open_picks(&idea, share).collect();
        if !photos.is_empty() {
            let words = format!(
                "✓ {} picked. ⌘Z undoes that",
                text::photos(photos.len() as u32)
            );
            self.mark_these(photos, cx, |mark| mark.with_flag(Flag::Pick));
            self.say(words, cx);
        }
    }

    /// The user thinks differently about some photos now.
    pub fn weigh_again(&mut self) {
        if self.page() == Some(Page::Picks) {
            (self.suggesting.is_stale, self.suggesting.is_outdated) = (true, true);
        }
    }

    /// Asks what to suggest, again and again as long as there's more to find.
    pub fn follow_suggestions(&mut self, cx: &mut Context<Self>) {
        let looking = self.status.look.is_some();
        let was_looking = std::mem::replace(&mut self.suggesting.was_looking, looking);
        let is_over = was_looking && !looking;
        self.suggesting.is_stale |= is_over;
        if self.page().is_none() {
            (self.suggesting.asking, self.suggesting.is_answering) = (None, false);
            return;
        }
        if self.suggesting.asking.is_some() && !is_over {
            return;
        }
        self.suggesting.asking = Some(cx.spawn(async move |this, cx| {
            loop {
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
                // A large library takes longer, and shouldn't keep a Mac busy.
                let rest = (started.elapsed() * 20).clamp(FEWEST_REST, LONGEST_REST);
                cx.background_executor().timer(rest).await;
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
            Some(Page::Picks) => suggesting.is_choosing != Some(false),
            _ => return false,
        };
        is_busy || suggesting.is_answering || suggesting.is_stale && !self.is_page_in_use()
    }

    /// Finds out more about what's on the page, if there is more.
    fn ask(&mut self, cx: &mut Context<Self>) -> Option<Task<anyhow::Result<Found>>> {
        let part = self.library.shown().1;
        let in_use = self.is_page_in_use();
        let suggesting = &mut self.suggesting;
        let (is_new, is_busy) = match page_of(&part)? {
            Page::CleanUp => {
                let review = suggesting.review.as_ref();
                (review.is_none(), review.is_some_and(|r| r.is_busy))
            }
            Page::Albums => {
                let ideas = suggesting.ideas.as_ref();
                (ideas.is_none(), ideas.is_some_and(|i| i.is_busy))
            }
            Page::Picks => {
                let choosing = suggesting.is_choosing;
                (choosing.is_none(), choosing == Some(true))
            }
            Page::Idea => (false, false),
        };
        if !is_new && (in_use || !is_busy && !suggesting.is_stale) {
            return None;
        }
        (suggesting.is_stale, suggesting.is_outdated) = (false, false);
        if page_of(&part) == Some(Page::Picks) {
            let pick = self.library.picker();
            let (scope, given) = (suggesting.scope.clone(), suggesting.given.clone());
            return Some(cx.background_spawn(async move {
                let (idea, is_busy) = pick(&scope, &given)?;
                Ok(Found::Picks(idea, is_busy))
            }));
        }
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

    /// Shows what was found, unless the user has moved on.
    fn found(&mut self, found: anyhow::Result<Found>, cx: &mut Context<Self>) {
        self.suggesting.is_answering = false;
        let (_, part, _) = self.library.shown();
        let is_first = match page_of(&part) {
            Some(Page::CleanUp) => self.suggesting.review.is_none(),
            Some(Page::Picks) => self.suggesting.is_choosing.is_none(),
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
            (Ok(Found::Picks(idea, is_busy)), Part::Idea(old, share)) if old.is_picks => {
                let has_few = (1..=FEW).contains(&(idea.unseen as usize));
                if !is_busy && has_few && !self.suggesting.has_fetched {
                    self.suggesting.has_fetched = true;
                    self.library.fetch(&idea.all);
                }
                self.suggesting.is_choosing = Some(is_busy);
                let name = old.name.clone();
                self.turn_to(Part::Idea(Arc::new(Idea { name, ..idea }), share));
            }
            (Err(error), _) => {
                // Asking the same again wouldn't help.
                self.suggesting.review.get_or_insert_default().is_busy = false;
                self.suggesting.ideas.get_or_insert_default().is_busy = false;
                self.suggesting.is_choosing = Some(false);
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
            // That was the user's idea.
            (Some((idea, _)), _) if idea.is_picks => return,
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
            Page::Picks => (
                suggesting.is_choosing != Some(false),
                "There's nothing to pick here",
            ),
            Page::Idea => (false, "No photos here"),
        };
        Some(if is_busy {
            "Looking at your photos…"
        } else {
            nothing
        })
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
            Page::Idea | Page::Picks => self.idea_bar(cx),
        };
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
        } else if idea.is_picks && self.suggesting.is_choosing != Some(false) {
            words.push("Pica is still looking at these, so there may be better ones".into());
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
        if !idea.is_picks {
            buttons.push(
                button("decline", "Not Interested")
                    .on_click(cx.listener(|this, _, _, cx| this.decline_ideas(cx))),
            );
        }
        buttons.push(
            chip("save idea", "Save as Album…", !idea.is_picks)
                .on_click(cx.listener(|this, _, _, cx| this.save_idea(cx))),
        );
        if idea.is_picks && *now != Share::All && !idea.best.is_empty() {
            match self.open_picks(idea, *now).count() as u32 {
                0 => words.push("All of these are picked".into()),
                open => buttons.push(
                    chip(
                        "pick these",
                        format!("Pick These {}", text::thousands(open)),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.pick_suggested(cx))),
                ),
            }
        }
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

/// Between two questions.
const FEWEST_REST: Duration = Duration::from_secs(1);
const LONGEST_REST: Duration = Duration::from_secs(10);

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
