//! Auto Picks and Auto Rejects: what Pica would pick of the photos on screen, and what
//! it would reject.
//!
//! They're filters like any other, so they work in every view and for whatever is
//! shown. Each decision counts at once, and a moment later Pica thinks again about
//! the rest. [`crate::suggest`] asks for that.

use crate::{
    dialog::chip,
    editing::Step,
    suggest::{FEW, Wish, bar_of},
    text,
    window::{Pica, button},
};
use gpui::{Context, Div, IntoElement, Stateful, prelude::*};
use pica_library::{Advice, Among, Auto, Flag, Mark, Part, PhotoSet, Show, Stack};
use std::sync::Arc;

/// What's left to decide of the latest advice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// How many there are in both choices of picks.
    best: u32,
    each: u32,
    /// How many of those on screen could be picked.
    picks: u32,
    /// How many could be rejected, and how many bytes these are.
    rejects: u32,
    bytes: u64,
}

/// Whether two filters only differ in how many of the same there are.
fn is_same_kind(one: Option<Auto>, other: Auto) -> bool {
    one.is_some_and(|one| (one == Auto::Rejects) == (other == Auto::Rejects))
}

impl Pica {
    /// What's shown of what Pica thinks, or will be in a moment.
    pub fn auto(&self) -> Option<Auto> {
        let auto = self.library.filter().auto?;
        let (_, part, show) = self.library.shown();
        // Cards of albums stand for others, and suggestions are what they are.
        let applies = !part.is_suggested() && !matches!(show, Show::Albums(_));
        applies.then_some(auto)
    }

    /// Shows only what Pica would pick or reject, or everything again.
    pub fn show_auto(&mut self, auto: Auto, cx: &mut Context<Self>) {
        let is_on = is_same_kind(self.auto(), auto);
        if !is_on && self.lacks_judge(Wish::Auto(auto), cx) {
            return;
        }
        self.leave_suggestions(cx);
        self.change_filter(cx, |filter| {
            (filter.auto, filter.flag) = ((!is_on).then_some(auto), None);
        });
    }

    /// Goes back from a page with suggestions to what it was about.
    fn leave_suggestions(&mut self, cx: &mut Context<Self>) {
        while self.library.shown().1.is_suggested() && self.go_out(cx) {}
    }

    /// The same as [`show_auto`](Self::show_auto), but if some photos are selected, only
    /// of these. Once that's shown, does what Pica suggests to all of them.
    pub fn follow_auto(&mut self, auto: Auto, cx: &mut Context<Self>) {
        if is_same_kind(self.auto(), auto) {
            // Nobody can agree to what they haven't seen.
            if self.view.filter.auto == self.library.filter().auto {
                self.agree(cx);
            }
            return;
        }
        if self.lacks_judge(Wish::Auto(auto), cx) {
            return;
        }
        let chosen = match self.is_choice() && !self.is_overview() && self.current().is_none() {
            true => {
                let grid = &self.stage.borrow().grid;
                grid.selection.among(grid.photos())
            }
            false => Vec::new(),
        };
        let is_folded = |photo: &u32| matches!(self.stack_at(*photo), Stack::Folded(_));
        let folded: Vec<u32> = chosen.iter().copied().filter(is_folded).collect();
        let is_all = chosen.len() == self.view.photos.len();
        self.leave_suggestions(cx);
        if !chosen.is_empty() && !is_all {
            let (source, part, show) = self.library.shown();
            let among = Among {
                name: text::photos(chosen.len() as u32),
                photos: self.library.with_stacks(&chosen, &folded),
                part,
                show,
            };
            self.show_part_of(source, Part::Among(Arc::new(among)), Show::Photos, cx);
        }
        self.show_auto(auto, cx);
    }

    /// Shows one of each thing, or only the best again.
    pub fn other_share(&mut self, cx: &mut Context<Self>) {
        self.change_filter(cx, |filter| {
            filter.auto = match filter.auto {
                Some(Auto::Best) => Some(Auto::Each),
                Some(Auto::Each) => Some(Auto::Best),
                other => other,
            };
        });
    }

    /// What Pica would do with the photos that are shown, as far as the user hasn't
    /// decided.
    fn open_advice(&self) -> Option<(Flag, Vec<u32>)> {
        let advice = self.view.advice.as_ref()?;
        let marks = self.library.marks();
        let is_open = |photo: &u32| marks.get(*photo).flag() == Flag::Undecided;
        Some(match self.view.filter.auto? {
            Auto::Best => (Flag::Pick, advice.best.iter().filter(is_open).collect()),
            Auto::Each => (Flag::Pick, advice.each.iter().filter(is_open).collect()),
            Auto::Rejects => {
                let is_open = |photo: &u32| marks.get(*photo) == Mark::default();
                (
                    Flag::Reject,
                    advice.rejects.iter().filter(is_open).collect(),
                )
            }
        })
    }

    /// Picks or rejects all that Pica suggests.
    fn agree(&mut self, cx: &mut Context<Self>) {
        let Some((flag, photos)) = self.open_advice().filter(|(_, all)| !all.is_empty()) else {
            return;
        };
        let count = text::photos(photos.len() as u32);
        self.mark_these(photos, cx, |mark| mark.with_flag(flag));
        let words = match flag {
            Flag::Pick => format!("✓ {count} picked"),
            _ => format!("✕ {count} rejected"),
        };
        self.say(format!("{words}. ⌘Z undoes that"), cx);
    }

    /// Keeps what Pica would reject: the open photo, or those that are selected. They
    /// are never suggested again.
    pub fn keep_advised(&mut self, cx: &mut Context<Self>) {
        let mut photos = self.judged();
        photos.retain(|photo| self.could_go(*photo).is_some());
        let only = photos.len() == 1;
        if photos.is_empty() {
            return;
        }
        self.keep_these(photos, cx);
        // That's the end of looking at one.
        if self.current().is_some() {
            self.turn_page(1, cx);
        } else if only {
            self.step(crate::window::Step::On, false, cx);
        }
    }

    pub fn keep_these(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        self.library.spare(photos.clone(), true);
        if let Some(advice) = self.view.advice.as_ref().filter(|_| self.auto().is_some()) {
            self.library
                .follow_advice(Arc::new(advice.without(&photos)));
        }
        self.prompting.keep(&photos);
        self.weigh_again(cx);
        let stay = if photos.len() == 1 { "stays" } else { "stay" };
        let count = text::photos(photos.len() as u32);
        self.say(format!("{count} {stay}. ⌘Z undoes that"), cx);
        self.editing
            .history
            .push(Step::Spare { photos, page: None });
    }

    /// Counts what's left to decide.
    pub fn count_advice(&mut self) {
        self.suggesting.left = self.left().unwrap_or_default();
    }

    fn left(&self) -> Option<Left> {
        let advice = self.view.advice.as_ref()?;
        let marks = self.library.marks();
        let (flag, open) = self.open_advice()?;
        let count = |photos: &PhotoSet| {
            let left = |photo: &u32| marks.get(*photo).flag() != Flag::Reject;
            photos.iter().filter(left).count() as u32
        };
        if flag == Flag::Pick {
            return Some(Left {
                best: count(&advice.best),
                each: count(&advice.each),
                picks: open.len() as u32,
                ..Left::default()
            });
        }
        let sizes = advice.review.faulty.iter().flat_map(|own| &own.could_go);
        let open_ones: PhotoSet = open.iter().copied().collect();
        let mut seen = PhotoSet::default();
        let sizes = sizes.filter(|own| open_ones.contains(own.0) && seen.insert(own.0));
        Some(Left {
            rejects: open.len() as u32,
            bytes: sizes.map(|own| own.1).sum(),
            ..Left::default()
        })
    }

    /// Why there's nothing to see.
    pub fn nothing_advised(&self) -> Option<&'static str> {
        let advice = self.view.advice.as_ref()?;
        Some(match self.view.filter.auto? {
            _ if self.is_still_looking() => self.still_looking(),
            Auto::Rejects if !advice.review.is_thorough => {
                "Nothing was taken twice at the same time"
            }
            Auto::Rejects => "Nothing here has to go",
            _ => "There's nothing to pick here",
        })
    }

    /// What Pica would do, and what to do with that. It's there while nothing is
    /// selected.
    pub fn advice_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (auto, advice) = (self.view.filter.auto?, self.view.advice.as_ref()?);
        let unused = self.stage.borrow().grid.selection.count() == 0;
        if self.status.error.is_some() || !unused {
            return None;
        }
        let (words, buttons) = match auto {
            Auto::Rejects => self.rejects_bar(advice, cx),
            _ => self.picks_bar(auto, advice, cx),
        };
        bar_of(words, buttons)
    }

    fn picks_bar(
        &self,
        auto: Auto,
        advice: &Advice,
        cx: &mut Context<Self>,
    ) -> (Vec<String>, Vec<Stateful<Div>>) {
        let left = self.suggesting.left;
        let mut words = Vec::new();
        let mut buttons = Vec::new();
        if left.best < left.each {
            for (id, label, count, own) in [
                ("best", "The Best", left.best, Auto::Best),
                ("each", "One of Each", left.each, Auto::Each),
            ] {
                let label = format!("{label} {}", text::thousands(count));
                let other = cx.listener(move |this, _, _, cx| {
                    this.change_filter(cx, |filter| filter.auto = Some(own));
                });
                buttons.push(chip(id, label, own == auto).on_click(other));
            }
        }
        let unseen = advice.review.unseen.len() as u32;
        if self.status.fetch.is_some() {
            buttons.push(self.stop_fetching(cx));
        } else if self.is_still_looking() {
            words.push("Pica is still looking at these, so there may be better ones".into());
        } else if unseen as usize > FEW {
            words.push(format!(
                "Pica knows {} only by their dates",
                text::photos(unseen)
            ));
            buttons.push(self.fetch_button("Look at Them", unseen, cx, |this| {
                let advice = this.view.advice.as_ref();
                advice.map_or(Vec::new(), |advice| advice.review.unseen.clone())
            }));
        }
        if left.best > 0 {
            let save = cx.listener(|this, _, _, cx| this.save_picks(cx));
            buttons.push(button("save picks", "Save as Album…").on_click(save));
            match left.picks {
                0 => words.insert(0, "All of these are picked".into()),
                open => buttons.push(
                    chip(
                        "agree",
                        format!("Pick These {}", text::thousands(open)),
                        true,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.agree(cx))),
                ),
            }
        }
        (words, buttons)
    }

    /// Asks what to call the album that the picks become, and where to put it.
    fn save_picks(&mut self, cx: &mut Context<Self>) {
        let (Some(advice), Some(auto)) = (&self.view.advice, self.view.filter.auto) else {
            return;
        };
        let marks = self.library.marks();
        let set = if auto == Auto::Each {
            &advice.each
        } else {
            &advice.best
        };
        let left = |photo: &u32| marks.get(*photo).flag() != Flag::Reject;
        let photos = set.iter().filter(left).collect();
        let name = format!("Best of {}", self.heading().0);
        self.choose_album(photos, Some(name), cx);
    }

    fn rejects_bar(
        &self,
        advice: &Advice,
        cx: &mut Context<Self>,
    ) -> (Vec<String>, Vec<Stateful<Div>>) {
        let Left { rejects, bytes, .. } = self.suggesting.left;
        let mut words = Vec::new();
        if rejects > 0 {
            let count = text::photos(rejects);
            words.push(format!("{count} could go, {}", text::bytes(bytes)));
        }
        words.extend(self.blind_spot(&advice.review));
        let mut buttons = self.look_buttons(&advice.review, cx);
        if rejects > 0 {
            let compare = cx.listener(|this, _, _, cx| this.clean_up(cx));
            buttons.push(button("clean up these", "Compare in Clean Up").on_click(compare));
            let label = format!("Reject These {}", text::thousands(rejects));
            let agree = cx.listener(|this, _, _, cx| this.agree(cx));
            buttons.push(chip("agree", label, true).on_click(agree));
        }
        (words, buttons)
    }
}
