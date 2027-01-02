//! Cleaning up: goes through photos that could go, one group after another.
//!
//! Pica only points at them. It's the user who rejects them, with the keys that do
//! so everywhere, or says that they stay. Then they are never suggested again.

use crate::{
    dialog::Dialog,
    editing::Step,
    suggest::{Page, Wish},
    text,
    window::{ACCENT, BORDER, Pica, SECONDARY, button},
};
use gpui::{AppContext as _, Context, Div, IntoElement, Stateful, div, prelude::*, px, rgb};
use pica_grid::Bits;
use pica_library::{Auto, Change, Fault, Faulty, Flag, Mark, Part, Review, Show, TRASH, View};
use std::{ops::Range, sync::Arc};

/// What a kind of suggestion is called, and what it's about.
fn about(fault: Fault) -> (&'static str, &'static str) {
    match fault {
        Fault::Copied => (
            "Copies",
            "The same file twice on a drive. One of them always stays",
        ),
        Fault::Double => (
            "Duplicates",
            "The same picture again, in another size or quality",
        ),
        Fault::Similar => (
            "Similar",
            "Several shots of the same thing. The best come first",
        ),
        Fault::Blurry => ("Blurry", "Out of focus, shaken, or too dark"),
        Fault::Note => ("Screenshots", "Screens, receipts and the like"),
    }
}

/// Whether photos are shown together with better ones, so that a group is decided
/// at once.
fn has_groups(fault: Fault) -> bool {
    matches!(fault, Fault::Double | Fault::Similar)
}

/// The photos that the grid should mark. If all of them could go, there's no need.
pub fn doubtful(part: &Part) -> Arc<Bits> {
    match part {
        Part::Faulty(faulty) if has_groups(faulty.fault) => {
            Arc::new(faulty.could_go.iter().map(|own| own.0).collect())
        }
        _ => Arc::default(),
    }
}

/// The positions of groups that have one of these photos.
fn groups_with(view: &View, is_one: impl Fn(u32) -> bool) -> Vec<Range<usize>> {
    let groups = view.events.iter().map(|event| {
        let positions = view.positions(event);
        positions.start as usize..positions.end as usize
    });
    let has_one = |group: &Range<usize>| view.photos[group.clone()].iter().any(|p| is_one(*p));
    groups.filter(has_one).collect()
}

impl Pica {
    /// Suggests which of the photos on screen could go. On that page, rejects what
    /// it suggests in the selected group.
    pub fn clean_up(&mut self, cx: &mut Context<Self>) {
        if self.page() == Some(Page::CleanUp) {
            self.reject_suggested(cx);
        } else if !self.lacks_judge(Wish::CleanUp, cx) {
            self.show_page(Part::Faulty(Arc::default()), Show::Photos, cx);
        }
    }

    /// Goes through everything, and not only through what was taken at the same time.
    pub fn look_at_everything(&mut self, cx: &mut Context<Self>) {
        if self.auto() == Some(Auto::Rejects) {
            self.suggesting.is_thorough = true;
            return self.follow_suggestions(cx);
        }
        let review = self.suggesting.review.as_mut();
        if let Some(review) = review.filter(|review| !review.is_thorough) {
            // There's more to come from now on.
            (review.is_thorough, review.is_busy) = (true, true);
            self.suggesting.is_thorough = true;
            self.suggesting.is_stale = true;
            // Now, and not when it would be time for the next question.
            self.suggesting.asking = None;
            self.deselect(cx);
            self.follow_suggestions(cx);
            cx.notify();
        }
    }

    /// What could go, if that's on screen.
    fn faulty(&self) -> Option<&Arc<Faulty>> {
        match &self.view.part {
            Part::Faulty(faulty) => Some(faulty),
            _ => None,
        }
    }

    /// The kind of suggestion that's shown.
    fn fault(&self) -> Fault {
        let first = || {
            let open = |fault: &Fault| self.suggesting.open[*fault as usize].0 > 0;
            Fault::ALL.into_iter().find(open)
        };
        self.suggesting.fault.or_else(first).unwrap_or_default()
    }

    pub fn show_fault(&mut self, cx: &mut Context<Self>) {
        let review = self.suggesting.review.as_ref();
        if let Some(review) = review.filter(|_| self.page() == Some(Page::CleanUp)) {
            let faulty = review.faulty[self.fault() as usize].clone();
            self.turn_to(Part::Faulty(faulty));
            cx.notify();
        }
    }

    pub fn next_fault(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.page() == Some(Page::CleanUp) {
            let now = self.fault() as usize;
            let after = (1..5).map(|step| (now as isize + by * step).rem_euclid(5));
            let after = after.map(|at| Fault::ALL[at as usize]);
            let open = &self.suggesting.open;
            let next = after.into_iter().find(|fault| open[*fault as usize].0 > 0);
            self.suggesting.fault = next.or(self.suggesting.fault);
            self.show_fault(cx);
        }
    }

    /// Whether the user hasn't said anything about a photo yet.
    fn is_open(&self, photo: u32) -> bool {
        self.library.marks().get(photo) == Mark::default()
    }

    /// Counts what's left to decide.
    pub fn count_suggestions(&mut self) {
        let Some(review) = &self.suggesting.review else {
            return;
        };
        let count = |faulty: &Arc<Faulty>| {
            // Of a copy, only one of the files goes, whatever the photo is like.
            let is_copy = faulty.fault == Fault::Copied;
            let open = faulty.could_go.iter();
            let open = open.filter(|own| is_copy || self.is_open(own.0));
            open.fold((0, 0), |all, own| (all.0 + 1, all.1 + own.1))
        };
        self.suggesting.open = review.faulty.each_ref().map(count);
        self.suggesting.rejected = self.rejected_here().len() as u32;
    }

    /// The selected photos' groups.
    fn chosen_groups(&self) -> Vec<Range<usize>> {
        let stage = self.stage.borrow();
        groups_with(&self.view, |p| stage.grid.selection.contains(p))
    }

    /// What could still go in some groups.
    fn open_in(&self, groups: &[Range<usize>]) -> Vec<u32> {
        let Some(faulty) = self.faulty() else {
            return Vec::new();
        };
        let photos = groups
            .iter()
            .flat_map(|group| &self.view.photos[group.clone()]);
        let open = photos.filter(|photo| faulty.is_suggested(**photo) && self.is_open(**photo));
        open.copied().collect()
    }

    /// Selects what could go in the next group that isn't decided.
    fn next_group(&mut self, cx: &mut Context<Self>) {
        let after = self.chosen_groups().last().map_or(0, |group| group.end);
        let Some(faulty) = self.faulty().cloned() else {
            return;
        };
        let all = groups_with(&self.view, |photo| {
            faulty.is_suggested(photo) && self.is_open(photo)
        });
        let next = all.iter().find(|group| group.start >= after);
        let Some(group) = next.or(all.first()).cloned() else {
            self.deselect(cx);
            self.say("That was the last one", cx);
            return;
        };
        let photos = self.open_in(std::slice::from_ref(&group));
        self.with_stage(cx, |stage| {
            stage.grid.selection.range(&photos, photos[0]);
            // All of it, and in any case the beginning.
            stage.grid.camera.reveal(group.end as u32 - 1);
            stage.grid.camera.reveal(group.start as u32);
        });
        self.look_up(cx);
    }

    /// Goes to the next group once there's nothing left to decide in this one.
    /// Returns whether that's so.
    pub fn is_group_done(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.faulty().is_some_and(|f| has_groups(f.fault)) || self.current().is_some() {
            return false;
        }
        let groups = self.chosen_groups();
        let is_done = !groups.is_empty() && self.open_in(&groups).is_empty();
        if is_done {
            self.next_group(cx);
        }
        is_done
    }

    /// Rejects what's suggested in the selected groups, whatever is selected there.
    fn reject_suggested(&mut self, cx: &mut Context<Self>) {
        let Some(fault) = self.faulty().map(|faulty| faulty.fault) else {
            return;
        };
        let groups = self.chosen_groups();
        if fault == Fault::Copied {
            return self.say(format!("⌘⇧⌫ moves the extra copies to the {TRASH}"), cx);
        }
        if !has_groups(fault) && !groups.is_empty() {
            return self.decide(Flag::Reject, cx);
        }
        let photos = self.open_in(&groups);
        self.mark_these(photos, cx, |mark| mark.with_flag(Flag::Reject));
        self.next_group(cx);
    }

    /// Rejects all that's suggested on this page. Anywhere else, that's what Pica would
    /// reject of the photos there.
    pub fn reject_all(&mut self, cx: &mut Context<Self>) {
        if self.page() != Some(Page::CleanUp) {
            return self.follow_auto(Auto::Rejects, cx);
        }
        let faulty = self.faulty().filter(|f| f.fault != Fault::Copied);
        if faulty.is_none() {
            return;
        }
        let all = 0..self.view.photos.len();
        let photos = self.open_in(std::slice::from_ref(&all));
        if photos.is_empty() {
            return;
        }
        let count = photos.len() as u32;
        self.mark_these(photos, cx, |mark| mark.with_flag(Flag::Reject));
        self.say(
            format!("{} rejected. ⌘Z undoes that", text::photos(count)),
            cx,
        );
    }

    /// Keeps the selected photos, or all of their group if none of them could go.
    /// They are never suggested again.
    pub fn keep_suggested(&mut self, cx: &mut Context<Self>) {
        if self.page() != Some(Page::CleanUp) {
            return self.keep_advised(cx);
        }
        let Some(before) = self.faulty().filter(|f| f.fault != Fault::Copied).cloned() else {
            return;
        };
        let mut photos = self.judged();
        photos.retain(|photo| before.is_suggested(*photo));
        if photos.is_empty() && has_groups(before.fault) && self.current().is_none() {
            photos = self.open_in(&self.chosen_groups());
        }
        if photos.is_empty() {
            return;
        }
        // The next one has to be found while these are still there.
        if self.current().is_some() {
            self.turn_page(1, cx);
        } else if has_groups(before.fault) {
            self.next_group(cx);
        } else if photos.len() == 1 {
            self.step(crate::window::Step::On, false, cx);
        }
        let after = Arc::new(before.without(&photos));
        self.library.spare(photos.clone(), true);
        self.suggesting.is_outdated = true;
        self.show_faulty(after.clone(), cx);
        let stay = if photos.len() == 1 { "stays" } else { "stay" };
        let count = text::photos(photos.len() as u32);
        self.say(format!("{count} {stay}. ⌘Z undoes that"), cx);
        self.editing.history.push(Step::Spare {
            photos,
            page: Some((before, after)),
        });
    }

    /// Takes the word of the user back that photos have to stay, or gives it again.
    /// Returns whether they can be seen after that.
    pub fn spare_again(
        &mut self,
        photos: &[u32],
        faulty: &Arc<Faulty>,
        spare: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.library.spare(photos.to_vec(), spare);
        self.suggesting.is_outdated = true;
        let is_here = self.page() == Some(Page::CleanUp);
        if is_here {
            self.suggesting.fault = Some(faulty.fault);
            self.show_faulty(faulty.clone(), cx);
        }
        self.suggesting.is_stale = true;
        is_here && !spare
    }

    /// Shows another version of one of the lists.
    fn show_faulty(&mut self, faulty: Arc<Faulty>, cx: &mut Context<Self>) {
        if let Some(review) = &mut self.suggesting.review {
            review.faulty[faulty.fault as usize] = faulty.clone();
        }
        // Otherwise, the page could change to another list once this one is empty.
        self.suggesting.fault = Some(faulty.fault);
        self.count_suggestions();
        self.show_fault(cx);
    }

    /// What a photo is shown with, if that's what it was compared with.
    pub fn group_of(&self, photo: u32) -> Option<Vec<u32>> {
        self.faulty().filter(|faulty| has_groups(faulty.fault))?;
        let groups = groups_with(&self.view, |own| own == photo);
        let group = groups.into_iter().next()?;
        Some(self.view.photos[group].to_vec())
    }

    /// Selects all of a group for a comparison. What could go says little without
    /// what would stay.
    pub fn select_group(&mut self, cx: &mut Context<Self>) {
        let groups = self.chosen_groups();
        if let ([group], Some(faulty)) = (&groups[..], self.faulty())
            && has_groups(faulty.fault)
        {
            let photos = self.view.photos[group.clone()].to_vec();
            self.with_stage(cx, |stage| {
                stage.grid.selection.range(&photos, photos[0]);
            });
        }
    }

    /// Asks whether extra copies should go to the Trash: those of the selected
    /// photos, or all of them.
    fn ask_extra(&mut self, cx: &mut Context<Self>) {
        let Some(faulty) = self.faulty() else { return };
        let photos = match self.targets() {
            none if none.is_empty() => faulty.photos.clone(),
            chosen => chosen,
        };
        let (find, source) = (self.library.extra_finder(), self.view.source);
        let found = cx.background_spawn(async move { find(source, &photos) });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if this.dialog.is_some() || this.page() != Some(Page::CleanUp) {
                    return;
                }
                match found {
                    Ok(found) if found.photos > 0 => {
                        this.dialog = Some(Dialog::Trash(found, None));
                        cx.notify();
                    }
                    Ok(_) => this.say("These copies can't be reached now", cx),
                    Err(error) => this.say(format!("{error:#}"), cx),
                }
            });
        })
        .detach();
    }

    /// Moves what's rejected, or extra copies while those are shown, to the Trash.
    /// Asks first. A cloud library has a trash of its own.
    pub fn trash_unwanted(&mut self, cx: &mut Context<Self>) {
        let trash = Change::Trashed(true);
        let faulty = self.faulty().cloned();
        if faulty.as_ref().is_some_and(|f| f.fault == Fault::Copied) {
            self.ask_extra(cx);
        } else if let Some(source) = self.cloud().map(|source| source.id).filter(|_| {
            // Anywhere else, that's what ⌫ is for.
            faulty.is_some() && self.cloud_allows(&trash)
        }) {
            let photos = self.rejected_here();
            if !photos.is_empty() {
                self.library.change(source, trash, photos);
            }
        } else {
            self.ask_trash(cx);
        }
    }

    /// What the user has rejected of the photos that this is about.
    fn rejected_here(&self) -> Vec<u32> {
        let Some(review) = &self.suggesting.review else {
            return Vec::new();
        };
        let suggested = review.faulty.iter().flat_map(|faulty| &faulty.photos);
        let all = review.rejected.iter().chain(suggested).copied();
        let marks = self.library.marks();
        let mut all: Vec<u32> = all
            .filter(|photo| marks.get(*photo).flag() == Flag::Reject)
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Chooses what kind of suggestions to show.
    pub fn fault_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.faulty().map(|faulty| faulty.fault);
        div()
            .flex()
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .children(Fault::ALL.map(|fault| {
                let on = now == Some(fault);
                let count = self.suggesting.open[fault as usize].0;
                div()
                    .id(about(fault).0)
                    .px(px(8.0))
                    .h(px(20.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .rounded_md()
                    .whitespace_nowrap()
                    .text_color(rgb(if on { 0xffffff } else { SECONDARY }))
                    .when(on, |part| part.bg(rgb(ACCENT)))
                    .hover(|s| s.text_color(rgb(0xffffff)))
                    .child(about(fault).0)
                    .when(count > 0, |part| part.child(text::thousands(count)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.suggesting.fault = Some(fault);
                        this.show_fault(cx);
                    }))
            }))
    }

    /// What to say about the suggestions on screen, and what can be done with all of
    /// them.
    pub fn clean_bar(&self, cx: &mut Context<Self>) -> (Vec<String>, Vec<Stateful<Div>>) {
        let suggesting = &self.suggesting;
        let (Some(review), Some(faulty)) = (&suggesting.review, self.faulty()) else {
            return Default::default();
        };
        let (count, bytes) = suggesting.open[faulty.fault as usize];
        let mut words = Vec::new();
        if count > 0 {
            words.push(match faulty.fault {
                Fault::Copied => format!("Extra copies take {}", text::bytes(bytes)),
                _ => format!("{} could go, {}", text::photos(count), text::bytes(bytes)),
            });
            words.push(about(faulty.fault).1.into());
        }
        words.extend(self.blind_spot(review));
        let mut buttons = self.look_buttons(review, cx);
        let trash = |label: String| {
            button("trash them", label)
                .on_click(cx.listener(|this, _, _, cx| this.trash_unwanted(cx)))
        };
        if faulty.fault == Fault::Copied {
            if count > 0 {
                buttons.push(trash(format!("Move Extra Copies to {TRASH}…")));
            }
            return (words, buttons);
        }
        if suggesting.rejected > 0 {
            let count = text::thousands(suggesting.rejected);
            let cloud = self.cloud().filter(|source| source.can.trash);
            buttons.push(trash(match cloud {
                Some(source) => format!("Move {count} Rejected to Trash of {}", source.drive),
                None => format!("Move {count} Rejected to {TRASH}…"),
            }));
        }
        if count > 0 {
            let label = format!("Reject All {}", text::thousands(count));
            buttons.push(
                button("reject all", label)
                    .on_click(cx.listener(|this, _, _, cx| this.reject_all(cx))),
            );
        }
        (words, buttons)
    }

    /// What the latest suggestions are made of.
    fn review(&self) -> Option<&Review> {
        let advice = self.view.advice.as_ref().map(|advice| &advice.review);
        advice.or(self.suggesting.review.as_ref())
    }

    /// Buttons to find out more about the photos that this is about.
    pub fn look_buttons(&self, review: &Review, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let mut buttons = Vec::new();
        if !review.is_thorough && !review.is_busy {
            buttons.push(
                button("everything", "Look at Everything")
                    .on_click(cx.listener(|this, _, _, cx| this.look_at_everything(cx))),
            );
        }
        if self.status.fetch.is_some() {
            buttons.push(self.stop_fetching(cx));
        } else if !review.unseen.is_empty() {
            let (likely, all) = (review.likely.len() as u32, review.unseen.len() as u32);
            if likely > 0 && likely < all {
                let what = "Look at Likely Duplicates";
                buttons.push(self.fetch_button(what, likely, cx, |this| {
                    let review = this.review();
                    review.map_or(Vec::new(), |review| review.likely.clone())
                }));
            }
            if review.is_thorough {
                buttons.push(self.fetch_button("Look at All", all, cx, |this| {
                    let review = this.review();
                    review.map_or(Vec::new(), |review| review.unseen.clone())
                }));
            }
        }
        buttons
    }

    /// What Pica can't tell yet.
    pub fn blind_spot(&self, review: &Review) -> Option<String> {
        let unseen = review.unseen.len() as u32;
        if self.status.fetch.is_some() || review.is_busy {
            return Some("Still looking".into());
        }
        if !review.is_thorough {
            return Some("Only what was taken at the same time was compared".into());
        }
        (unseen > 0).then(|| format!("{} not looked at yet", text::photos(unseen)))
    }

    /// Buttons for the group that's selected.
    pub fn group_buttons(&self, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let fault = self.faulty().map(|faulty| faulty.fault);
        match fault {
            None => Vec::new(),
            Some(Fault::Copied) => vec![
                button("trash them", format!("Move Extra Copies to {TRASH}…"))
                    .on_click(cx.listener(|this, _, _, cx| this.trash_unwanted(cx))),
            ],
            Some(fault) => {
                let reject = has_groups(fault).then(|| {
                    button("reject these", "Reject Suggested")
                        .on_click(cx.listener(|this, _, _, cx| this.clean_up(cx)))
                });
                let keep = button("keep these", "Keep")
                    .on_click(cx.listener(|this, _, _, cx| this.keep_suggested(cx)));
                reject.into_iter().chain([keep]).collect()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pica_library::Event;

    #[test]
    fn groups_are_found_by_their_photos() {
        let event = |first, photos| Event {
            first,
            photos,
            taken: (0, 0),
            name: None,
            near: None,
            cover: 0,
        };
        let view = View {
            photos: Arc::new([5, 6, 7, 8, 9]),
            events: Arc::new([event(0, 2), event(2, 1), event(3, 2)]),
            ..View::default()
        };
        let with = |photos: &[u32]| groups_with(&view, |photo| photos.contains(&photo));
        assert_eq!(with(&[6]), vec![0..2]);
        assert_eq!(with(&[7, 9, 8]), vec![2..3, 3..5]);
        assert!(with(&[1]).is_empty());
    }

    #[test]
    fn only_what_is_next_to_better_ones_is_marked() {
        let part = |fault| {
            Part::Faulty(Arc::new(Faulty {
                fault,
                could_go: vec![(3, 10), (8, 10)],
                ..Faulty::default()
            }))
        };
        let marked = doubtful(&part(Fault::Similar));
        assert!(marked.contains(3) && marked.contains(8) && !marked.contains(4));
        assert!(!doubtful(&part(Fault::Blurry)).contains(3));
        assert!(!doubtful(&Part::All).contains(3));
    }
}
